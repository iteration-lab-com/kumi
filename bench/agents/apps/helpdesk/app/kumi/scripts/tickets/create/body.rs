pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(org_id) = cx.db.my_org(cx.actor.id)? else { return Err(Error::Unauthorized) };
    let priority = input.priority.unwrap_or("normal".to_string());
    let id = cx.db.insert_ticket(org_id, cx.actor.id, &input.subject, &input.body, &priority, cx.now)?;
    Ok(Output { id, status: "open".to_string(), priority })
}
