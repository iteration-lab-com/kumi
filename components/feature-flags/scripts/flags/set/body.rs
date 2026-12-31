pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // A name a script writes out: lower-case letters, digits, hyphens, dots and underscores.
    if !input.name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.')) {
        return Err(Error::Invalid("name: lower-case letters, digits, hyphens, dots and underscores only".to_string()));
    }
    let subject_id = match (input.scope.as_str(), input.subject_id) {
        ("all", _) => 0,
        (_, Some(id)) => id,
        (_, None) => return Err(Error::Invalid("subject_id: say which user or team the row is for".to_string())),
    };
    let enabled = if input.enabled { 1 } else { 0 };
    match cx.db.row(&input.name, &input.scope, subject_id)? {
        Some(row) => cx.db.change(enabled, cx.now, row.id)?,
        None => cx.db.make(&input.name, &input.scope, subject_id, enabled, cx.now)?,
    };
    Ok(Output { enabled: input.enabled })
}
