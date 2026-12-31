pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(article) = cx.db.article(&input.slug)? else { return Err(Error::NotFound) };
    // Paragraphs are separated by an empty line.
    let paragraphs = article.body.split("\n\n").map(|text| text.to_string()).collect::<Vec<_>>();
    Ok(Output { tags: cx.db.tags(article.id)?, paragraphs, more: cx.db.more(article.author_id, article.id)?, article })
}
