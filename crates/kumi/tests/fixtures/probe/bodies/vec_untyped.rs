pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let v = vec![1, 2, 3];
    let mut t = 1;
    for x in &v {
        t = t * x * 40000;
    }
    let _ = input;
    Ok(Output { out: format!("{t}"), n: 0 })
}
