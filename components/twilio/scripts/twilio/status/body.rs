pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let err_code = input.error_code.as_deref().unwrap_or("").trim();
    let changed = cx.db.update_status(input.message_sid.trim(), input.message_status.trim(), err_code, cx.now)?;
    Ok(Output { updated: changed > 0 })
}
