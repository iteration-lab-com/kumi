// The most files one thing holds.
const MOST: i64 = 20;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // A kind is a word of the app's own: 'invoice', 'customer'.
    if !input.kind.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') {
        return Err(Error::Invalid("kind: lower-case letters, digits and underscores only".to_string()));
    }
    // An id in a request is a claim, not a right. Asked before the file is kept: a file for
    // something the caller may not see is never stored.
    if !may_see(cx, &input.kind, input.id)? {
        return Err(Error::Forbidden);
    }
    if cx.db.count(&input.kind, input.id)? >= MOST {
        return Err(Error::Invalid(format!("doc: this already has {MOST} files, which is as many as it holds; remove one first")));
    }
    let file = cx.files.keep(&input.doc)?;
    cx.db.insert(&input.kind, input.id, cx.actor.id, file, &input.doc.name, input.doc.size, &input.doc.content_type, cx.now)?;
    Ok(Output { attached: file, file_name: input.doc.name.clone() })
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
