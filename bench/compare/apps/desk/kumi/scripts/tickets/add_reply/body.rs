pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let ticket = cx.db.ticket(input.id)?.ok_or(Error::NotFound)?;
    if cx.actor.role != "agent" && ticket.customer_id != cx.actor.id {
        return Err(Error::NotFound);
    }
    if ticket.status != "open" {
        return Err(Error::TicketClosed);
    }
    if cx.db.author_exists(cx.actor.id)?.is_none() {
        return Err(Error::NotFound);
    }
    let reply_id = cx.db.insert_reply(ticket.id, cx.actor.id, &input.body, cx.now)?;
    cx.db.bump_ticket(cx.now, ticket.id)?;
    cx.jobs.tickets_notify_reply(0, ticket.id, reply_id);
    Ok(Output { id: ticket.id, reply_id, reply_count: ticket.reply_count + 1 })
}
