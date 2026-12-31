pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let s = input.s.as_str();
    let k = input.b.clamp(0, 30) as usize;
    let safe = s.get(..k).unwrap_or("?");
    let by_chars: String = s.chars().take(k).collect();
    // Panics past the end of the text and inside a character.
    let head = &s[..k];
    let tail = &s[k..];
    Ok(Output { out: format!("{safe}|{by_chars}|{head}|{tail}"), n: head.len() as i64 })
}
