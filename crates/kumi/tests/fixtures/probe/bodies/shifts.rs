const KB: i64 = 1 << 10;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let b = input.b;
    // Panics when the shift is negative or 64 and more.
    let one = 1i64 << b;
    let masked = (input.a >> 3) & 0xff;
    let flags = (b as u8) | 0b1000_0001;
    let toggled = flags ^ 0x0f;
    let inverted = !input.a;
    Ok(Output { out: format!("{one} {masked} {flags} {toggled} {inverted} {KB}"), n: one.saturating_add(KB) })
}
