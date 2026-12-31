pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(invoice) = cx.db.invoice(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    let lines = cx.db.lines(input.id)?;
    Ok(Output { invoice, lines })
}
