pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let base = 10i64;
    let add = |x: i64| x + base;
    // A variable of the same name in a later block is not the one the closure sees.
    let n = {
        let base = 1000i64;
        add(input.b) + base
    };
    Ok(Output { out: format!("{n}"), n })
}
