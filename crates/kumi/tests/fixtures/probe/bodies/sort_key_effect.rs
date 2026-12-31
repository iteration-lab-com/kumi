pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    // How often a sort asks for a key is the sort's business: the count below is whatever
    // the compiled algorithm makes it.
    let mut asked = 0i64;
    let mut v = vec![input.b, 5, 3, 9, 1, 7, 3];
    v.sort_by_key(|x| {
        asked += 1;
        *x % 4
    });
    Ok(Output { out: format!("{:?}", v), n: asked })
}
