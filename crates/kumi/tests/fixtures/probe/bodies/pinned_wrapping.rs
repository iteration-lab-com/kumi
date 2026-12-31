pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let a = 5;
    let pinned: i32 = a;
    let b = a.wrapping_mul(1_000_000_000);
    let _ = (input, pinned);
    Ok(Output { out: format!("{b}"), n: b as i64 })
}
