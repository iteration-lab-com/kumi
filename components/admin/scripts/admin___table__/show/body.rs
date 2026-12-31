pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(row) = cx.db.row(input.id)? else { return Err(Error::NotFound) };
    Ok(Output { row })
}
