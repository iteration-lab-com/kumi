pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if cx.db.remove(input.id)? == 0 {
        return Err(Error::NotFound);
    }
    Ok(Output { id: input.id })
}
