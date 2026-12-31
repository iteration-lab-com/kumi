pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let a = 10;
    let pinned: i32 = a;
    let e = if input.b > 30 { 12u32 } else { 3u32 };
    let b = a.pow(e);
    Ok(Output { out: format!("{b} {pinned}"), n: 0 })
}
