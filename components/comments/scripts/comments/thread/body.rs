pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // An id in an address is a claim, not a right: whoever may not see the thing does not
    // read what was said about it.
    if !may_see(cx, &input.kind, input.id)? {
        return Err(Error::Forbidden);
    }
    let comments = cx.db.comments(cx.actor.id, &input.kind, input.id)?;
    Ok(Output { comments, kind: input.kind, id: input.id })
}

/// Whether the caller may see the thing a comment is on, and so read and write its thread.
/// The component cannot know: a comment is on "invoice 17", and only your app knows whose
/// invoice 17 is. So as copied the answer is no, for every kind, and this script refuses
/// everyone. For each kind people comment on, add the query your app already uses to decide
/// who sees the thing, and an arm here (README, "Decide who may comment on what"):
///
///     "invoice" => Ok(cx.db.my_invoice(id, cx.actor.id)?.is_some()),
fn may_see(cx: &mut Cx, kind: &str, id: i64) -> Result<bool, Error> {
    let _ = (cx.actor.id, id);
    match kind {
        _ => Ok(false),
    }
}
