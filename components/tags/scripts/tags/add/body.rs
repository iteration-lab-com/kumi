// The most tags one user puts on one thing.
const MOST: i64 = 20;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // A kind is a word of the app's own: 'invoice', 'customer'.
    if !input.kind.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') {
        return Err(Error::Invalid("kind: lower-case letters, digits and underscores only".to_string()));
    }
    // A tag is a short plain word or two, kept in lower case so that "Urgent" and "urgent" are one.
    let name = input.name.to_lowercase();
    if !name.chars().all(|c| c.is_alphanumeric() || c == ' ' || c == '-') {
        return Err(Error::Invalid("name: letters, digits, spaces and hyphens only".to_string()));
    }
    // The tag is the caller's own, on an id the caller names. Nothing is asked about whose
    // the thing is, because nothing is told: a tag is seen by its user only, so tagging an
    // id says nothing about the row and shows it to nobody. (For tags a team shares, the
    // README says what to add.)
    if cx.db.there(cx.actor.id, &input.kind, input.id, &name)?.is_none() {
        if cx.db.count(cx.actor.id, &input.kind, input.id)? >= MOST {
            return Err(Error::TooMany);
        }
        cx.db.add(cx.actor.id, &input.kind, input.id, &name, cx.now)?;
    }
    Ok(Output { name })
}
