fn capital(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => format!("{}{}", c.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let words: Vec<String> = input.s.split(' ').map(capital).collect();
    let mut ends = input.s.chars();
    let last = ends.next_back();
    let first = ends.next();
    let middle = ends.as_str().to_string();
    let mut nums = 0..input.b;
    let top = nums.next_back();
    let after = nums.next_back();
    let mut items = words.iter();
    let tail = items.next_back().cloned().unwrap_or_default();
    let ext = input.s.split('.').next_back().unwrap_or("none");
    Ok(Output { out: format!("{words:?} {last:?} {first:?} {middle:?} {top:?} {after:?} {tail} {ext}"), n: nums.count() as i64 })
}
