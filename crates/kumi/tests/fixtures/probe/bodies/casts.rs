pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let a = input.a;
    let b8 = a as u8;
    let i32v = a as i32;
    let us = a as usize;
    let back = (a as u32) as i64;
    let neg = (b8 as i8) as i64;
    let short = input.s.len() as i64 - 3;
    let ch = (97 + input.b.clamp(0, 25)) as u8 as char;
    let flag = (a > 0) as i64;
    let code = ch as u32;
    let out = format!("{b8} {i32v} {us} {back} {neg} {short} {ch} {flag} {code}");
    Ok(Output { out, n: i32v as i64 + flag })
}
