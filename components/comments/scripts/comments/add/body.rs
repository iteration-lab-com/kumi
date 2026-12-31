pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // A kind is a word of the app's own: 'invoice', 'customer'.
    if !input.kind.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') {
        return Err(Error::Invalid("kind: lower-case letters, digits and underscores only".to_string()));
    }
    // An id in a request is a claim, not a right: whoever may not see the thing may not
    // write on it.
    if !may_see(cx, &input.kind, input.id)? {
        return Err(Error::Forbidden);
    }
    cx.db.add(&input.kind, input.id, cx.actor.id, &input.body, cx.now)?;
    Ok(Output { added: true })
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
