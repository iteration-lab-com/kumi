pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut c = input.b;
    let mut f = move || {
        c += 1;
        c
    };
    let a = f();
    let b = f();
    Ok(Output { out: format!("{a} {b} {c}"), n: c })
}
