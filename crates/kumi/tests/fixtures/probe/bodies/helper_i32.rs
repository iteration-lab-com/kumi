fn small(x: i32) -> i32 {
    x.wrapping_mul(1_000_000)
}
fn id<>(x: i32) -> i32 {
    x
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let a = 70000;
    let b = small(a);
    let c = id(3) * 1_000_000_000;
    let _ = input;
    Ok(Output { out: format!("{b} {c}"), n: b as i64 })
}
