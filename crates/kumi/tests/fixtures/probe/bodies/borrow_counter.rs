pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut c = input.b;
    let mut total = 0i64;
    let mut add = |x: i64| {
        c += x;
        total += c;
    };
    add(1);
    add(2);
    let names: Vec<String> = vec!["a".to_string(), "b".to_string()];
    let mut seen = Vec::new();
    names.iter().for_each(|n| seen.push(n.len() as i64 + c));
    Ok(Output { out: format!("{c} {total} {:?}", seen), n: c })
}
