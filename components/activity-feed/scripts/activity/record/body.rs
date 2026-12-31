pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let link = input.link.unwrap_or_default();
    // A link is a path of this app: `/invoices/17`. Never an address someone typed.
    if !link.is_empty() && (!link.starts_with('/') || link.starts_with("//")) {
        return Err(Error::Invalid("link: must be a path of this app, such as /invoices/17".to_string()));
    }
    // --- Recording. This line, with the query `record`, is what a script of your own takes
    // --- over (README: "Recording from a script"): whose feed, who did it, a short fixed
    // --- name for what happened, the sentence to show, and where it leads.
    cx.db.record(&input.audience, input.audience_id, Some(cx.actor.id), &input.verb, &input.summary, &link, cx.now)?;
    // --- The entry is part of this call: if the call fails, nothing was recorded.
    Ok(Output { recorded: true })
}
