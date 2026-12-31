pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    // Numbers without a type that stay small, and one that meets a typed value later.
    let mut steps = 0;
    let mut acc = 1;
    for i in 0..input.b.clamp(0, 20) {
        steps += 1;
        acc = acc * 2 + i;
    }
    Ok(Output { out: format!("{steps}"), n: acc })
}
