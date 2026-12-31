pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let tag = input.tag.unwrap_or_default().to_lowercase();
    let carriers = if tag.is_empty() { Vec::new() } else { cx.db.carriers(cx.actor.id, &tag)? };
    Ok(Output { tags: cx.db.all(cx.actor.id)?, tag, carriers })
}
