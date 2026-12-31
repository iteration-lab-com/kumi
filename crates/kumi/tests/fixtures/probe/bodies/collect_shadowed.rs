pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    // The typed `let` takes the first `out`; the name is then bound again, and the Output takes
    // the second one.
    let out = input.s.chars().filter(|c| c.is_ascii_digit()).collect();
    let kept: Vec<char> = out;
    let out = format!("{} {:?}", kept.len(), kept.first());
    Ok(Output { out, n: input.a })
}
