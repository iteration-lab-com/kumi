pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let limit = input.limit.unwrap_or(20);
    let tickets = if cx.actor.role == "agent" {
        match input.status.as_deref() {
            Some(status) => cx.db.agent_status(status, limit)?,
            None => cx.db.agent_all(limit)?,
        }
    } else {
        match input.status.as_deref() {
            Some(status) => cx.db.customer_status(cx.actor.id, status, limit)?,
            None => cx.db.customer_all(cx.actor.id, limit)?,
        }
    };
    Ok(Output { tickets })
}
