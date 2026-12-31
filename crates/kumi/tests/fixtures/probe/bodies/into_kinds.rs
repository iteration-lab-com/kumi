fn wide(n: i64) -> i64 {
    n
}
fn maybe(x: Option<String>) -> usize {
    x.map_or(0, |s| s.len())
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let small = input.b as i32;
    let byte = input.s.bytes().next().unwrap_or(65);
    let f: f64 = small.into();
    let c: char = byte.into();
    let one: i64 = (input.b > 0).into();
    let code: u32 = 'æ'.into();
    let text: String = 'x'.into();
    let n = wide(small.into()) + wide(byte.into());
    let size = maybe(input.s.clone().into());
    let tight: Result<u8, _> = input.b.try_into();
    let loose: i16 = input.b.try_into().unwrap_or(-1);
    Ok(Output { out: format!("{f} {f:?} {c} {one} {code} {text} {size} {tight:?} {loose}"), n })
}
