pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(card) = cx.db.card_with_access(input.id, cx.actor.id)? else {
        return Err(Error::NotFound);
    };
    if card.role == "viewer" {
        return Err(Error::Forbidden);
    }
    if card.version != input.expected_version {
        return Err(Error::Conflict(helpers::util::conflict_json(
            input.expected_version,
            card.version,
            card.column_id,
            card.position,
            &card.title,
            &card.description,
            &card.priority,
            card.assignee_id,
            card.updated_at,
        )));
    }
    let priority = match input.priority.as_str() {
        "low" => "low",
        "medium" => "medium",
        "high" => "high",
        "urgent" => "urgent",
        _ => return Err(Error::Invalid("priority: must be low, medium, high, or urgent".to_string())),
    };
    if let Some(aid) = input.assignee_id
        && cx.db.assignee_check(card.team_id, aid)?.is_none()
    {
        return Err(Error::Invalid("assignee_id: user is not in this workspace".to_string()));
    }
    let title = input.title.trim();
    if title.is_empty() {
        return Err(Error::Invalid("title: cannot be blank".to_string()));
    }
    let desc = input.description.as_deref().unwrap_or("").trim();
    let sent_at = input.client_sent_at.unwrap_or(cx.now);

    let updated = cx.db.update_card(
        title,
        desc,
        priority,
        input.assignee_id,
        cx.now,
        sent_at,
        card.id,
        input.expected_version,
    )?;
    if updated == 0 {
        return Err(Error::Conflict(helpers::util::conflict_json(
            input.expected_version,
            card.version + 1,
            card.column_id,
            card.position,
            &card.title,
            &card.description,
            &card.priority,
            card.assignee_id,
            card.updated_at,
        )));
    }
    let new_version = card.version + 1;
    let detail = format!("Updated \"{title}\" (priority {priority}, v{new_version})");
    let _audit_id = cx.db.insert_audit(card.team_id, card.board_id, card.id, cx.actor.id, &detail, cx.now)?;
    cx.jobs.jobs_dispatch_event(0, card.team_id, card.board_id, Some(card.id), "card.updated", &detail);

    Ok(Output {
        id: card.id,
        version: new_version,
        updated_at: cx.now,
    })
}
