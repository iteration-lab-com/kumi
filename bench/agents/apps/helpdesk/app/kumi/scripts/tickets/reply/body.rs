pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let customer = cx.actor.role == "customer";
    if customer && input.internal {
        return Err(Error::Forbidden);
    }
    let ticket = if customer { cx.db.own_ticket(input.id, cx.actor.id)? } else { cx.db.org_ticket(input.id, cx.actor.id)? };
    let Some(ticket) = ticket else { return Err(Error::NotFound) };
    if ticket.status == "closed" {
        return Err(Error::TicketClosed);
    }
    let id = cx.db.insert_reply(ticket.id, cx.actor.id, &input.body, input.internal, cx.now)?;
    cx.db.touch(ticket.id, cx.now)?;
    Ok(Output { id, ticket_id: ticket.id, internal: input.internal })
}
