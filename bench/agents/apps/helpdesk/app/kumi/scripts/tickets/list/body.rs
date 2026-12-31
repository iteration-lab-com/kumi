pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let status = input.status.unwrap_or_default();
    let limit = input.limit.unwrap_or(20);
    let tickets = match cx.actor.role.as_str() {
        "customer" => cx.db.own_tickets(cx.actor.id, &status, limit)?,
        _ => cx.db.org_tickets(cx.actor.id, &status, limit)?,
    };
    Ok(Output { tickets })
}
