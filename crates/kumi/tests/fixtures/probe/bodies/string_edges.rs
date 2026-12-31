pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let s = input.s.clone();
    let first: String = s.chars().take(2).collect();
    let rev: String = s.chars().rev().collect();
    let upper = s.to_uppercase();
    let words: Vec<&str> = s.split(' ').collect();
    let joined = words.join("|");
    let padded = format!("{:>6}|{:<6}|{:^6}|{:06}|{:+}", first, first, first, input.b, input.b);
    let cmp = s.as_str() > "m";
    let bytes = s.len();
    let pos = s.find('a').map(|p| p as i64).unwrap_or(-1);
    Ok(Output { out: format!("{rev} {upper} {joined} {padded} {cmp} {bytes} {pos} {:?}", s.split_once('.')), n: s.chars().count() as i64 })
}
