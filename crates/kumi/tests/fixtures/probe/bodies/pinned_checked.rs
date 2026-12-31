pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let a = 100000;
    let pinned: i32 = a;
    let b = a.checked_mul(100000);
    let c = a.saturating_mul(100000);
    let d = a.overflowing_mul(100000);
    let _ = (input, pinned);
    Ok(Output { out: format!("{:?} {} {:?}", b, c, d), n: 0 })
}
