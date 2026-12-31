// The most words of one search.
const WORDS: usize = 8;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let q = input.q.unwrap_or_default();
    // What the index is asked: `"ada"* "love"*`: every word, each as a beginning. Each word is letters and digits inside quotes, so nothing a caller types is an operator of the full-text language or an error in it.
    let words: Vec<String> = q.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).take(WORDS).map(|w| format!("\"{w}\"*")).collect();
    let searched = !q.is_empty();
    let hits = if words.is_empty() { Vec::new() } else { cx.db.find(&words.join(" "), cx.actor.id)? };
    Ok(Output { hits, q, searched })
}
