pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    // The order a HashSet is walked in is the standard library's to decide.
    let mut seen: HashSet<String> = HashSet::new();
    for w in input.s.split(' ') {
        seen.insert(w.to_string());
    }
    let words: Vec<String> = seen.into_iter().collect();
    Ok(Output { out: words.join(","), n: words.len() as i64 })
}
