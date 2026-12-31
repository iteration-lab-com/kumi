pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(access) = cx.db.board_access(input.board_id, cx.actor.id)? else {
        return Err(Error::NotFound);
    };
    if access.role == "viewer" {
        return Err(Error::Forbidden);
    }
    let Some(col) = cx.db.column_check(input.column_id, input.board_id)? else {
        return Err(Error::NotFound);
    };
    let priority = match input.priority.as_deref().unwrap_or("medium") {
        "low" => "low",
        "medium" => "medium",
        "high" => "high",
        "urgent" => "urgent",
        _ => return Err(Error::Invalid("priority: must be low, medium, high, or urgent".to_string())),
    };
    if let Some(aid) = input.assignee_id
        && cx.db.assignee_check(access.team_id, aid)?.is_none()
    {
        return Err(Error::Invalid("assignee_id: user is not in this workspace".to_string()));
    }
    let title = input.title.trim();
    if title.is_empty() {
        return Err(Error::Invalid("title: cannot be blank".to_string()));
    }
    let desc = input.description.as_deref().unwrap_or("").trim();
    let sent_at = input.client_sent_at.unwrap_or(cx.now);

    let shifted = cx.db.shift_down(input.board_id, input.column_id)?;
    let card_id = cx.db.insert_card(
        access.team_id,
        input.board_id,
        input.column_id,
        title,
        desc,
        priority,
        input.assignee_id,
        cx.now,
        sent_at,
    )?;
    let detail = format!("Created \"{title}\" in {} (shifted {shifted} cards)", col.name);
    let _audit_id = cx.db.insert_audit(access.team_id, input.board_id, card_id, cx.actor.id, &detail, cx.now)?;
    cx.jobs.jobs_dispatch_event(0, access.team_id, input.board_id, Some(card_id), "card.created", &detail);

    Ok(Output {
        id: card_id,
        column_id: input.column_id,
        position: 0,
        version: 1,
    })
}
