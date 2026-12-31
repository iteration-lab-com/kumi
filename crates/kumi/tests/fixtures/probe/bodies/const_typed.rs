const SMALL: u8 = 200;
const WIDE: i64 = 24 * 60 * 60 * 1000;
const NEG: i32 = -2_000_000_000;
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let a = SMALL.wrapping_add(100);
    let b = SMALL.checked_add(input.b.clamp(0, 100) as u8);
    let c = NEG.wrapping_sub(2_000_000_000);
    Ok(Output { out: format!("{a} {:?} {c}", b), n: WIDE + input.b })
}
