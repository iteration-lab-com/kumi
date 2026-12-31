fn mark(words: &mut Vec<String>) -> Option<usize> {
    let last = words.last_mut()?;
    last.push('?');
    let n = last.len();
    words.first_mut()?.push('!');
    Some(n)
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut words: Vec<String> = input.s.split(' ').filter(|w| w.len() == 5).map(str::to_string).collect();
    let n = mark(&mut words);
    // Most texts have no word of five letters.
    let Some(first) = words.first_mut() else { return Err(Error::Bad) };
    *first = first.to_uppercase();
    Ok(Output { out: format!("{} {n:?}", words.join(",")), n: 0 })
}
