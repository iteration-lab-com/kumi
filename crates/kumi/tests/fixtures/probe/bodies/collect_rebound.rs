fn joined(letters: Vec<char>) -> String {
    letters.iter().rev().collect()
}

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    // The name is bound again before the Output takes it, so the Output's field says nothing
    // about the first `collect()`: its type comes from the function it is handed to, and the
    // interpreter must not take the field's type for it.
    let out = input.s.chars().filter(|c| c.is_alphabetic()).collect();
    let out = joined(out);
    Ok(Output { out, n: input.a })
}
