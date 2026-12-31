//! Zero-dependency PNG decoder/resizer and multi-platform app icon generator for
//! `kumi desktop` and `kumi mobile`.
//!
//! Reads a single square PNG (typically 1024x1024, RGB/RGBA/Gray/Indexed, 8-bit) and writes:
//! - macOS `.icns` (`ic07` 128, `ic08` 256, `ic09` 512, `ic10` 1024)
//! - Windows `.ico` (32, 64, 256 PNG-in-ICO)
//! - Linux PNGs (256, 512)
//! - iOS `Assets.xcassets/AppIcon.appiconset` (1024 universal Xcode 14+ icon)
//! - Android `res/mipmap-{mdpi,hdpi,xhdpi,xxhdpi,xxxhdpi}/ic_launcher.png` (48..192)
use std::path::Path;

const PNG_SIG: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

/// Decoded 8-bit RGBA image.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % MOD;
        b = (b + a) % MOD;
    }
    (b << 16) | a
}

fn zlib_compress(data: &[u8]) -> Vec<u8> {
    let deflated = kumi_rt::gzip::deflate(data);
    let mut out = Vec::with_capacity(2 + deflated.len() + 4);
    out.push(0x78);
    out.push(0x9c);
    out.extend_from_slice(&deflated);
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = kumi_rt::gzip::crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Encode an 8-bit RGBA buffer as a standard PNG file.
pub fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    assert_eq!(rgba.len(), (width as usize) * (height as usize) * 4);
    let mut raw = Vec::with_capacity((height as usize) * ((width as usize) * 4 + 1));
    let stride = (width as usize) * 4;
    for y in 0..height as usize {
        raw.push(0); // filter type: None
        raw.extend_from_slice(&rgba[y * stride..(y + 1) * stride]);
    }
    let idat = zlib_compress(&raw);
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 6; // RGBA
    let mut out = Vec::with_capacity(64 + idat.len());
    out.extend_from_slice(&PNG_SIG);
    push_chunk(&mut out, b"IHDR", &ihdr);
    push_chunk(&mut out, b"IDAT", &idat);
    push_chunk(&mut out, b"IEND", &[]);
    out
}

// --- RFC 1950/1951 Inflate (pure Rust, zero unsafe, zero external crates) ---

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u32,
    count: u32,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0, buf: 0, count: 0 }
    }
    fn fill(&mut self, n: u32) -> Result<(), String> {
        while self.count < n {
            if self.pos >= self.data.len() {
                return Err("unexpected end of compressed PNG stream".into());
            }
            self.buf |= u32::from(self.data[self.pos]) << self.count;
            self.pos += 1;
            self.count += 8;
        }
        Ok(())
    }
    fn take(&mut self, n: u32) -> Result<u32, String> {
        if n == 0 {
            return Ok(0);
        }
        self.fill(n)?;
        let val = self.buf & ((1u32 << n) - 1);
        self.buf >>= n;
        self.count -= n;
        Ok(val)
    }
    fn align_byte(&mut self) {
        let drop = self.count & 7;
        self.buf >>= drop;
        self.count -= drop;
    }
    fn read_u16_le(&mut self) -> Result<u16, String> {
        self.align_byte();
        let lo = self.take(8)? as u16;
        let hi = self.take(8)? as u16;
        Ok(lo | (hi << 8))
    }
}

struct Huff {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huff {
    fn build(lengths: &[u8]) -> Result<Self, String> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if len as usize >= counts.len() {
                return Err("invalid Huffman code length in PNG".into());
            }
            if len > 0 {
                counts[len as usize] += 1;
            }
        }
        let mut offs = [0u16; 16];
        let mut total = 0u16;
        for bits in 1..16 {
            offs[bits] = total;
            total = total.checked_add(counts[bits]).ok_or("Huffman overflow")?;
        }
        let mut symbols = vec![0u16; total as usize];
        for (sym, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let idx = offs[len as usize] as usize;
                symbols[idx] = sym as u16;
                offs[len as usize] += 1;
            }
        }
        Ok(Self { counts, symbols })
    }

    fn decode(&self, bits: &mut Bits<'_>) -> Result<u16, String> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0i32;
        for len in 1..16 {
            code |= bits.take(1)? as i32;
            let count = i32::from(self.counts[len]);
            if code - count < first {
                let pos = (index + (code - first)) as usize;
                return self.symbols.get(pos).copied().ok_or_else(|| "corrupt Huffman symbol in PNG".into());
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err("invalid Huffman code in PNG".into())
    }
}

fn zlib_decompress(data: &[u8], max_out: usize) -> Result<Vec<u8>, String> {
    if data.len() < 6 {
        return Err("truncated zlib stream in PNG".into());
    }
    let cmf = data[0];
    let flg = data[1];
    if (cmf & 0x0f) != 8 || ((u16::from(cmf) << 8) | u16::from(flg)) % 31 != 0 {
        return Err("invalid zlib header in PNG".into());
    }
    let mut start = 2;
    if (flg & 0x20) != 0 {
        start += 4;
    }
    if start > data.len() {
        return Err("truncated zlib header in PNG".into());
    }
    let mut bits = Bits::new(&data[start..]);
    let mut out = Vec::new();
    const LEN_BASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
    const LEN_EXTRA: [u32; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
    const DIST_BASE: [u16; 30] =
        [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
    const DIST_EXTRA: [u32; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
    const CL_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

    loop {
        let bfinal = bits.take(1)?;
        let btype = bits.take(2)?;
        match btype {
            0 => {
                let len = bits.read_u16_le()? as usize;
                let nlen = bits.read_u16_le()?;
                if (len as u16) != !nlen {
                    return Err("corrupt stored deflate block in PNG".into());
                }
                if out.len() + len > max_out {
                    return Err("PNG image exceeds maximum decoded size".into());
                }
                for _ in 0..len {
                    out.push(bits.take(8)? as u8);
                }
            }
            1 | 2 => {
                let (lit_huff, dist_huff) = if btype == 1 {
                    let mut ll = vec![0u8; 288];
                    for x in &mut ll[0..144] {
                        *x = 8;
                    }
                    for x in &mut ll[144..256] {
                        *x = 9;
                    }
                    for x in &mut ll[256..280] {
                        *x = 7;
                    }
                    for x in &mut ll[280..288] {
                        *x = 8;
                    }
                    (Huff::build(&ll)?, Huff::build(&[5u8; 32])?)
                } else {
                    let hlit = bits.take(5)? as usize + 257;
                    let hdist = bits.take(5)? as usize + 1;
                    let hclen = bits.take(4)? as usize + 4;
                    let mut cl = [0u8; 19];
                    for i in 0..hclen {
                        cl[CL_ORDER[i]] = bits.take(3)? as u8;
                    }
                    let cl_huff = Huff::build(&cl)?;
                    let mut lengths = Vec::with_capacity(hlit + hdist);
                    while lengths.len() < hlit + hdist {
                        let sym = cl_huff.decode(&mut bits)?;
                        match sym {
                            0..=15 => lengths.push(sym as u8),
                            16 => {
                                let prev = *lengths.last().ok_or("invalid repeat in PNG Huffman table")?;
                                let rep = bits.take(2)? as usize + 3;
                                lengths.extend(std::iter::repeat_n(prev, rep));
                            }
                            17 => {
                                let rep = bits.take(3)? as usize + 3;
                                lengths.extend(std::iter::repeat_n(0u8, rep));
                            }
                            18 => {
                                let rep = bits.take(7)? as usize + 11;
                                lengths.extend(std::iter::repeat_n(0u8, rep));
                            }
                            _ => return Err("invalid code-length symbol in PNG".into()),
                        }
                    }
                    if lengths.len() > hlit + hdist {
                        return Err("overlong Huffman table in PNG".into());
                    }
                    (Huff::build(&lengths[..hlit])?, Huff::build(&lengths[hlit..])?)
                };
                loop {
                    let sym = lit_huff.decode(&mut bits)?;
                    if sym < 256 {
                        if out.len() >= max_out {
                            return Err("PNG image exceeds maximum decoded size".into());
                        }
                        out.push(sym as u8);
                    } else if sym == 256 {
                        break;
                    } else {
                        let li = (sym - 257) as usize;
                        if li >= LEN_BASE.len() {
                            return Err("invalid length symbol in PNG".into());
                        }
                        let length = usize::from(LEN_BASE[li]) + bits.take(LEN_EXTRA[li])? as usize;
                        let di = dist_huff.decode(&mut bits)? as usize;
                        if di >= DIST_BASE.len() {
                            return Err("invalid distance symbol in PNG".into());
                        }
                        let dist = usize::from(DIST_BASE[di]) + bits.take(DIST_EXTRA[di])? as usize;
                        if dist == 0 || dist > out.len() {
                            return Err("invalid back-reference in PNG".into());
                        }
                        if out.len() + length > max_out {
                            return Err("PNG image exceeds maximum decoded size".into());
                        }
                        for _ in 0..length {
                            let b = out[out.len() - dist];
                            out.push(b);
                        }
                    }
                }
            }
            _ => return Err("invalid deflate block type in PNG".into()),
        }
        if bfinal != 0 {
            break;
        }
    }
    Ok(out)
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let (a, b, c) = (i32::from(a), i32::from(b), i32::from(c));
    let p = a + b - c;
    let pa = (p - a).abs();
    let pb = (p - b).abs();
    let pc = (p - c).abs();
    if pa <= pb && pa <= pc {
        a as u8
    } else if pb <= pc {
        b as u8
    } else {
        c as u8
    }
}

/// Decode an 8-bit non-interlaced PNG (RGBA, RGB, Gray, GrayAlpha, or Indexed) to RGBA.
pub fn decode_png(bytes: &[u8]) -> Result<Image, String> {
    if bytes.len() < 33 || bytes[..8] != PNG_SIG {
        return Err("not a valid PNG file".into());
    }
    let mut pos = 8;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut bit_depth = 0u8;
    let mut color_type = 0u8;
    let mut interlace = 0u8;
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut idat = Vec::new();

    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
        let kind = &bytes[pos + 4..pos + 8];
        let end = pos + 8 + len;
        if end + 4 > bytes.len() {
            return Err("truncated PNG chunk".into());
        }
        let data = &bytes[pos + 8..end];
        match kind {
            b"IHDR" => {
                if len != 13 {
                    return Err("invalid PNG IHDR chunk".into());
                }
                width = u32::from_be_bytes(data[0..4].try_into().unwrap());
                height = u32::from_be_bytes(data[4..8].try_into().unwrap());
                bit_depth = data[8];
                color_type = data[9];
                interlace = data[12];
            }
            b"PLTE" => {
                for rgb in data.as_chunks::<3>().0 {
                    palette.push([rgb[0], rgb[1], rgb[2]]);
                }
            }
            b"tRNS" => trns.extend_from_slice(data),
            b"IDAT" => idat.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
        pos = end + 4;
    }

    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return Err(format!("PNG dimensions {width}x{height} are out of range (expected 1..=4096)"));
    }
    if bit_depth != 8 {
        return Err(format!("PNG bit depth {bit_depth} is not supported (export as 8-bit PNG)"));
    }
    if interlace != 0 {
        return Err("interlaced PNG icons are not supported (export as non-interlaced PNG)".into());
    }
    let bpp: usize = match color_type {
        0 => 1,
        2 => 3,
        3 => 1,
        4 => 2,
        6 => 4,
        _ => return Err(format!("unsupported PNG color type {color_type}")),
    };
    let stride = (width as usize) * bpp;
    let expected = (height as usize) * (stride + 1);
    let raw = zlib_decompress(&idat, expected + 64)?;
    if raw.len() < expected {
        return Err("decoded PNG image is smaller than declared dimensions".into());
    }

    let mut recon = vec![0u8; (height as usize) * stride];
    for y in 0..height as usize {
        let row_in = &raw[y * (stride + 1)..(y + 1) * (stride + 1)];
        let filter = row_in[0];
        let src = &row_in[1..];
        let row_off = y * stride;
        for x in 0..stride {
            let a = if x >= bpp { recon[row_off + x - bpp] } else { 0 };
            let b = if y > 0 { recon[row_off - stride + x] } else { 0 };
            let c = if y > 0 && x >= bpp { recon[row_off - stride + x - bpp] } else { 0 };
            let val = match filter {
                0 => src[x],
                1 => src[x].wrapping_add(a),
                2 => src[x].wrapping_add(b),
                3 => src[x].wrapping_add(((u16::from(a) + u16::from(b)) / 2) as u8),
                4 => src[x].wrapping_add(paeth(a, b, c)),
                _ => return Err(format!("invalid PNG scanline filter {filter}")),
            };
            recon[row_off + x] = val;
        }
    }

    let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);
    match color_type {
        6 => rgba.extend_from_slice(&recon),
        2 => {
            for rgb in recon.as_chunks::<3>().0 {
                rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
        }
        4 => {
            for ga in recon.as_chunks::<2>().0 {
                rgba.extend_from_slice(&[ga[0], ga[0], ga[0], ga[1]]);
            }
        }
        0 => {
            for &g in &recon {
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
        }
        3 => {
            for &idx in &recon {
                let rgb = palette.get(idx as usize).copied().unwrap_or([0, 0, 0]);
                let a = trns.get(idx as usize).copied().unwrap_or(255);
                rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
            }
        }
        _ => unreachable!(),
    }
    Ok(Image { width, height, rgba })
}

/// Resize an RGBA image using area-averaging when shrinking and bilinear sampling when enlarging.
pub fn resize_rgba(img: &Image, dst_w: u32, dst_h: u32) -> Image {
    if img.width == dst_w && img.height == dst_h {
        return Image { width: dst_w, height: dst_h, rgba: img.rgba.clone() };
    }
    let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    let sw = img.width as f64;
    let sh = img.height as f64;
    let dw = dst_w as f64;
    let dh = dst_h as f64;
    let sx_scale = sw / dw;
    let sy_scale = sh / dh;

    for dy in 0..dst_h {
        for dx in 0..dst_w {
            let (r, g, b, a) = if sx_scale >= 1.0 && sy_scale >= 1.0 {
                let x0 = ((dx as f64) * sx_scale).floor() as u32;
                let y0 = ((dy as f64) * sy_scale).floor() as u32;
                let x1 = (((dx + 1) as f64) * sx_scale).ceil().min(sw) as u32;
                let y1 = (((dy + 1) as f64) * sy_scale).ceil().min(sh) as u32;
                let mut sum = [0u64; 4];
                let mut cnt = 0u64;
                for sy in y0..y1.max(y0 + 1).min(img.height) {
                    for sx in x0..x1.max(x0 + 1).min(img.width) {
                        let i = ((sy * img.width + sx) as usize) * 4;
                        for (c, s) in sum.iter_mut().enumerate() {
                            *s += u64::from(img.rgba[i + c]);
                        }
                        cnt += 1;
                    }
                }
                let cnt = cnt.max(1);
                ((sum[0] / cnt) as u8, (sum[1] / cnt) as u8, (sum[2] / cnt) as u8, (sum[3] / cnt) as u8)
            } else {
                let fx = ((dx as f64 + 0.5) * sx_scale - 0.5).clamp(0.0, sw - 1.0);
                let fy = ((dy as f64 + 0.5) * sy_scale - 0.5).clamp(0.0, sh - 1.0);
                let x0 = fx.floor() as u32;
                let y0 = fy.floor() as u32;
                let x1 = (x0 + 1).min(img.width - 1);
                let y1 = (y0 + 1).min(img.height - 1);
                let tx = fx - f64::from(x0);
                let ty = fy - f64::from(y0);
                let sample = |x: u32, y: u32, c: usize| f64::from(img.rgba[((y * img.width + x) as usize) * 4 + c]);
                let mut px = [0u8; 4];
                for (c, slot) in px.iter_mut().enumerate() {
                    let top = sample(x0, y0, c) * (1.0 - tx) + sample(x1, y0, c) * tx;
                    let bot = sample(x0, y1, c) * (1.0 - tx) + sample(x1, y1, c) * tx;
                    *slot = (top * (1.0 - ty) + bot * ty).round().clamp(0.0, 255.0) as u8;
                }
                (px[0], px[1], px[2], px[3])
            };
            let oi = ((dy * dst_w + dx) as usize) * 4;
            out[oi] = r;
            out[oi + 1] = g;
            out[oi + 2] = b;
            out[oi + 3] = a;
        }
    }
    Image { width: dst_w, height: dst_h, rgba: out }
}

/// Load and validate a square app icon PNG from disk.
pub fn load_square_icon(path: &Path) -> Result<Image, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read icon `{}`: {e}", path.display()))?;
    let img = decode_png(&bytes).map_err(|e| format!("icon `{}`: {e}", path.display()))?;
    if img.width != img.height {
        return Err(format!("icon `{}` is {}x{}, but app icons must be square (e.g. 1024x1024)", path.display(), img.width, img.height));
    }
    if img.width < 64 {
        return Err(format!("icon `{}` is {}x{}; use at least 64x64 (1024x1024 recommended)", path.display(), img.width, img.height));
    }
    Ok(img)
}

/// Build an Apple `.icns` container with embedded 128, 256, 512 and 1024 PNG entries.
pub fn encode_icns(img: &Image) -> Vec<u8> {
    let entries: [(&[u8; 4], u32); 4] = [(b"ic07", 128), (b"ic08", 256), (b"ic09", 512), (b"ic10", 1024)];
    let mut body = Vec::new();
    for (tag, size) in entries {
        let resized = resize_rgba(img, size, size);
        let png = encode_png(size, size, &resized.rgba);
        body.extend_from_slice(tag);
        body.extend_from_slice(&((8 + png.len()) as u32).to_be_bytes());
        body.extend_from_slice(&png);
    }
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(b"icns");
    out.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
    out.extend_from_slice(&body);
    out
}

/// Build a Windows `.ico` container with embedded 32, 64 and 256 PNG entries.
pub fn encode_ico(img: &Image) -> Vec<u8> {
    let sizes: [u32; 3] = [32, 64, 256];
    let pngs: Vec<(u32, Vec<u8>)> = sizes
        .iter()
        .map(|&s| {
            let r = resize_rgba(img, s, s);
            (s, encode_png(s, s, &r.rgba))
        })
        .collect();
    let count = pngs.len() as u16;
    let mut out = Vec::new();
    // ICONDIR header: reserved=0, type=1 (ICO), count
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    let mut offset = 6u32 + u32::from(count) * 16;
    for (size, png) in &pngs {
        let dim = if *size >= 256 { 0u8 } else { *size as u8 };
        out.push(dim); // width
        out.push(dim); // height
        out.push(0); // palette
        out.push(0); // reserved
        out.extend_from_slice(&1u16.to_le_bytes()); // color planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += png.len() as u32;
    }
    for (_, png) in &pngs {
        out.extend_from_slice(png);
    }
    out
}

fn write_bin(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn write_macos_desktop_icon(dir: &Path, img: &Image) -> Result<(), String> {
    write_bin(&dir.join("Resources/AppIcon.icns"), &encode_icns(img))
}

pub fn write_linux_desktop_icons(dir: &Path, img: &Image) -> Result<(), String> {
    for size in [256u32, 512] {
        let r = resize_rgba(img, size, size);
        write_bin(&dir.join(format!("icons/{size}x{size}.png")), &encode_png(size, size, &r.rgba))?;
    }
    Ok(())
}

pub fn write_windows_desktop_icon(dir: &Path, img: &Image) -> Result<(), String> {
    write_bin(&dir.join("app.ico"), &encode_ico(img))
}

pub fn write_ios_app_icon(dir: &Path, img: &Image) -> Result<(), String> {
    let assets = dir.join("App/Assets.xcassets");
    let appicon = assets.join("AppIcon.appiconset");
    write_bin(&assets.join("Contents.json"), b"{\n  \"info\" : {\n    \"author\" : \"kumi\",\n    \"version\" : 1\n  }\n}\n")?;
    let r = resize_rgba(img, 1024, 1024);
    write_bin(&appicon.join("AppIcon-1024.png"), &encode_png(1024, 1024, &r.rgba))?;
    write_bin(
        &appicon.join("Contents.json"),
        br#"{
  "images" : [
    {
      "filename" : "AppIcon-1024.png",
      "idiom" : "universal",
      "platform" : "ios",
      "size" : "1024x1024"
    }
  ],
  "info" : {
    "author" : "kumi",
    "version" : 1
  }
}
"#,
    )
}

pub fn write_android_app_icons(dir: &Path, img: &Image) -> Result<(), String> {
    let buckets: [(&str, u32); 5] = [("mipmap-mdpi", 48), ("mipmap-hdpi", 72), ("mipmap-xhdpi", 96), ("mipmap-xxhdpi", 144), ("mipmap-xxxhdpi", 192)];
    for (folder, size) in buckets {
        let r = resize_rgba(img, size, size);
        write_bin(&dir.join(format!("app/src/main/res/{folder}/ic_launcher.png")), &encode_png(size, size, &r.rgba))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_roundtrip_resize_icns_and_ico() {
        let mut rgba = Vec::with_capacity(128 * 128 * 4);
        for y in 0..128u32 {
            for x in 0..128u32 {
                rgba.extend_from_slice(&[(x * 2) as u8, (y * 2) as u8, 237, 255]);
            }
        }
        let encoded = encode_png(128, 128, &rgba);
        let decoded = decode_png(&encoded).expect("decode roundtrip");
        assert_eq!((decoded.width, decoded.height), (128, 128));
        assert_eq!(decoded.rgba, rgba);

        let small = resize_rgba(&decoded, 48, 48);
        assert_eq!((small.width, small.height, small.rgba.len()), (48, 48, 48 * 48 * 4));

        let icns = encode_icns(&decoded);
        assert_eq!(&icns[0..4], b"icns");
        assert_eq!(u32::from_be_bytes(icns[4..8].try_into().unwrap()) as usize, icns.len());
        assert!(icns.windows(4).any(|w| w == b"ic10"));

        let ico = encode_ico(&decoded);
        assert_eq!(&ico[0..6], &[0, 0, 1, 0, 3, 0]);
    }
}
