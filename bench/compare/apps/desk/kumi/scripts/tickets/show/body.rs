pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let ticket = cx.db.ticket(input.id)?.ok_or(Error::NotFound)?;
    if cx.actor.role != "agent" && ticket.customer_id != cx.actor.id {
        return Err(Error::NotFound);
    }
    let replies = cx.db.replies(input.id)?;
    Ok(Output { ticket, replies })
}
