pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let mut v = vec![(input.b, 1i64), (input.b, 2i64), (0i64, 3i64)];
    v.sort_unstable_by_key(|x| x.0);
    Ok(Output { out: String::new(), n: v[0].1 })
}
