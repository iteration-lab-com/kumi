fn consume(s: String) -> usize {
    s.len()
}

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let mut n = 0usize;
    for _ in 0..2 {
        n += consume(input.s);
    }
    Ok(Output { out: format!("{n}"), n: input.b })
}
