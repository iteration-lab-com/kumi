pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let a = 200;
    let pinned: u8 = a;
    let b = a.wrapping_add(100);
    let c = a.checked_add(100);
    let _ = (input, pinned);
    Ok(Output { out: format!("{b} {:?}", c), n: 0 })
}
