pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let s = &input.s;
    let round = s.chars().eq(s.chars().rev());
    let lower = s.chars().ne(s.to_lowercase().chars());
    let order = s.split(' ').cmp("a b".split(' '));
    let mut looked = 0;
    let same = [1, 2, 3].iter().eq([1, 5, 3].iter().inspect(|_| looked += 1));
    let short = s.bytes().take(2).eq([97, 97]);
    let bytes = s.clone().into_bytes();
    let text = String::from_utf8(bytes.clone()).unwrap_or_default();
    Ok(Output { out: format!("{round} {lower} {order:?} {same} {looked} {short} {bytes:?} {text}"), n: bytes.len() as i64 })
}
