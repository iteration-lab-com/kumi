pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut words = input.s.split(' ');
    let two: Vec<&str> = words.by_ref().take(2).collect();
    Ok(Output { out: format!("{two:?} {:?}", words.next()), n: input.b })
}
