const PER_PAGE: i64 = 20;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(tag) = cx.db.tag(&input.slug)? else { return Err(Error::NotFound) };
    let pages = ((tag.total + PER_PAGE - 1) / PER_PAGE).max(1);
    let page = match input.page.as_deref() {
        None => 1,
        Some(text) => page_number(text, pages).ok_or(Error::NotFound)?,
    };
    let offset = (page - 1) * PER_PAGE;
    let cards = cx.db.cards(tag.id, offset)?;
    let ids: Vec<i64> = cards.iter().map(|card| card.id).collect();
    Ok(Output {
        count: if tag.total == 1 { "1 article".to_string() } else { format!("{} articles", tag.total) },
        tags: cx.db.card_tags(&ids)?,
        cards,
        tag,
        page,
        pages,
        newer: page - 1,
        older: if page < pages { page + 1 } else { 0 },
    })
}

/// `page` as a number from 1 to `pages`: digits only, so that `1.5`, `-1` and `abc` are no page.
fn page_number(text: &str, pages: i64) -> Option<i64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<i64>().ok().filter(|n| (1..=pages).contains(n))
}
