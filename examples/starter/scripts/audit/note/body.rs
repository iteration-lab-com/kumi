pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // The one line a script of your own adds, after it has done what it records:
    cx.db.audit(cx.now, Some(cx.actor.id), &input.action, &input.subject, input.detail.as_deref().unwrap_or(""))?;
    Ok(Output { recorded: true })
}
