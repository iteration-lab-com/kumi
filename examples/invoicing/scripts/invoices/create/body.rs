pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if cx.db.customer(input.customer_id, cx.actor.id)?.is_none() {
        return Err(Error::CustomerNotFound);
    }
    let id = cx.db.insert_invoice(cx.actor.id, input.customer_id, input.note.as_deref(), cx.now)?;
    Ok(Output { id })
}
