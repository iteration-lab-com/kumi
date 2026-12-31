pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let small: i32 = 5;
    let n = input.b + small;
    Ok(Output { out: input.s, n })
}
