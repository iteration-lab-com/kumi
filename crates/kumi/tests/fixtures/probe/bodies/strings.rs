pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let s = input.s.trim();
    let upper = s.to_uppercase();
    let lower = s.to_lowercase();
    let words: Vec<&str> = s.split(' ').collect();
    let first = words.first().copied().unwrap_or("");
    let rev: String = s.chars().rev().collect();
    let (left, right) = s.split_once('.').unwrap_or((s, ""));
    let at = s.find('a').map(|i| i as i64).unwrap_or(-1);
    let rep = s.replace("a", "_").replace('b', "B");
    let starts = s.starts_with("ab") || s.ends_with('.');
    let stripped = s.strip_prefix("a").unwrap_or(s);
    let trimmed = s.trim_matches(|c: char| c == '.' || c == '-');
    let n_ws = s.split_whitespace().count();
    let joined = words.join("+");
    let out = format!("{upper}|{lower}|{first}|{rev}|{left}|{right}|{at}|{rep}|{starts}|{stripped}|{trimmed}|{joined}");
    Ok(Output { out, n: n_ws as i64 + words.len() as i64 })
}
