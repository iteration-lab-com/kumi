pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // An id in an address is a claim, not a right: the page prints an address for each file
    // that opens it for an hour or two, so only whoever may see the thing gets the page.
    if !may_see(cx, &input.kind, input.id)? {
        return Err(Error::Forbidden);
    }
    let files = cx.db.files(cx.actor.id, &input.kind, input.id)?;
    Ok(Output { files, kind: input.kind, id: input.id })
}

/// Whether the caller may see the thing a file is attached to, and so list its files (each
/// with an address that opens the file) and attach more. The component cannot know: a file
/// is on "invoice 17", and only your app knows whose invoice 17 is. So as copied the answer
/// is no, for every kind, and this script refuses everyone. For each kind, add the query
/// your app already uses to decide who sees the thing, and an arm here (README, "Decide who
/// may attach to what"):
///
///     "invoice" => Ok(cx.db.my_invoice(id, cx.actor.id)?.is_some()),
fn may_see(cx: &mut Cx, kind: &str, id: i64) -> Result<bool, Error> {
    let _ = (cx.actor.id, id);
    match kind {
        _ => Ok(false),
    }
}
