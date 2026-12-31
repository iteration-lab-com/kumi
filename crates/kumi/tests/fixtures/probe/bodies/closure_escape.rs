pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    // The closure outlives the block its variable was made in.
    let scale = {
        let k = input.b;
        move |x: i64| x.saturating_mul(k)
    };
    let n = scale(3);
    Ok(Output { out: format!("{n}"), n })
}
