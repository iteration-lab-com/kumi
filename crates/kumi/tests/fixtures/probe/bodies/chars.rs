pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let s = input.s.clone();
    let lower = s.to_lowercase();
    let caps: String = s.chars().map(|c| if c.is_alphabetic() { c.to_ascii_uppercase() } else { c }).collect();
    let kinds: Vec<(bool, bool, bool, bool)> = s.chars().take(4).map(|c| (c.is_alphanumeric(), c.is_whitespace(), c.is_uppercase(), c.is_ascii_punctuation())).collect();
    let widths: Vec<usize> = s.chars().map(|c| c.len_utf8()).collect();
    let idx: Vec<(usize, char)> = s.char_indices().filter(|(_, c)| !c.is_ascii()).collect();
    let bytes = s.bytes().map(|b| b as i64).sum::<i64>();
    let trimmed = s.trim_matches(|c: char| c == 'a' || c == ' ').to_string();
    let starts = s.starts_with(|c: char| c.is_ascii_lowercase());
    let lines = "a\nb\r\nc".lines().count();
    let nth = s.chars().nth(2);
    let last = s.chars().last();
    let cut = s.char_indices().nth(3).map(|(i, _)| &s[..i]).unwrap_or(&s).to_string();
    Ok(Output { out: format!("{lower} {caps} {:?} {:?} {:?} {trimmed} {starts} {lines} {:?} {:?} {cut}", kinds, widths, idx, nth, last), n: bytes })
}
