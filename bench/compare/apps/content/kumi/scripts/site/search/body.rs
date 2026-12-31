pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let q = input.q.to_ascii_lowercase();
    if !q.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b' ') {
        return Err(Error::Invalid("q: letters, digits and spaces only".to_string()));
    }
    // Titles that start with q are those from q up to, not including, q with its last character raised by one.
    let mut upper = q.clone();
    let Some(last) = upper.pop() else { return Err(Error::Invalid("q: is required".to_string())) };
    upper.push((last as u8 + 1) as char);
    let cards = cx.db.cards(&q, &upper)?;
    let ids: Vec<i64> = cards.iter().map(|card| card.id).collect();
    Ok(Output { tags: cx.db.card_tags(&ids)?, cards, q })
}
