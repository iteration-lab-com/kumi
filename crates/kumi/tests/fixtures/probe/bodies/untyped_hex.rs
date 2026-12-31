pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let a = -1;
    let b = !0;
    let _ = input;
    Ok(Output { out: format!("{:x} {:b} {:o} {:x}", a, a, a, b), n: 0 })
}
