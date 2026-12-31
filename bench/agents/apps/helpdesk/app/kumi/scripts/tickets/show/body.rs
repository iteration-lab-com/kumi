pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let customer = cx.actor.role == "customer";
    let ticket = if customer { cx.db.own_ticket(input.id, cx.actor.id)? } else { cx.db.org_ticket(input.id, cx.actor.id)? };
    let Some(ticket) = ticket else { return Err(Error::NotFound) };
    let replies = if customer { cx.db.public_replies(ticket.id)? } else { cx.db.all_replies(ticket.id)? };
    Ok(Output { ticket, replies })
}
