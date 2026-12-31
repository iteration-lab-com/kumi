pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let changed = cx.db.save(
        input.__column:int*__,
        &input.__column:text__,
        input.__column:text?__.as_deref(),
        input.id,
    )?;
    if changed == 0 {
        return Err(Error::NotFound);
    }
    Ok(Output { id: input.id })
}
