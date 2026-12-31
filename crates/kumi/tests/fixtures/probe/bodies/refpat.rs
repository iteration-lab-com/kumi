pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let o = Some(input.s.clone());
    let n = match o { Some(ref t) => t.len() as i64, None => 0 };
    Ok(Output { out: String::new(), n })
}
