fn half(x: u8) -> u8 {
    x / 2
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    // Written without a type, and past what fits the smallest: the type is the one of its use.
    let step = 200;
    let mut left = 250;
    left -= half(step);
    let big = 3_000_000_000;
    let far = cx.now + big * 4;
    let mut total = 0;
    for w in input.s.split(' ') {
        total += w.len() * 1000;
    }
    let shift = 1 << 20;
    let mask: i64 = shift - 1;
    let turned = half(left).wrapping_mul(7);
    Ok(Output { out: format!("{left} {far} {total} {mask} {turned}"), n: input.b * step_of(input.b) })
}
fn step_of(n: i64) -> i64 {
    let up = 1000;
    let down = -1000;
    if n > 0 { up } else { down }
}
