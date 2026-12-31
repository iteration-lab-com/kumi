pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    // A closure that captures nothing may outlive its block. The interpreter does not look
    // at what a closure uses, so it refuses this one.
    let f = {
        let g = |x: i64| x.saturating_add(1);
        g
    };
    let n = f(input.b);
    Ok(Output { out: format!("{n}"), n })
}
