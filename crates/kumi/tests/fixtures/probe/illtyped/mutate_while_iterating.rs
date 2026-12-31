pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let mut v = vec![input.b];
    for x in &v {
        v.push(*x);
    }
    Ok(Output { out: input.s, n: v.len() as i64 })
}
