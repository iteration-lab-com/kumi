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
    let Some(target_col) = cx.db.column_by_id(input.target_column_id, card.board_id)? else {
        return Err(Error::NotFound);
    };
    let from_col_name = match cx.db.column_by_id(card.column_id, card.board_id)? {
        Some(c) => c.name,
        None => format!("#{}", card.column_id),
    };

    let mode = input.reindex_mode.as_deref().unwrap_or("full");
    let (new_pos, reindexed) = if mode == "fractional" {
        let top = cx.db.min_col_pos(card.board_id, input.target_column_id)?;
        let pos = match top {
            Some(p) => p.saturating_sub(1),
            None => 0,
        };
        (pos, 0)
    } else {
        let closed = cx.db.close_source_gap(card.board_id, card.column_id, card.position, card.id)?;
        let opened = cx.db.open_target_gap(card.board_id, input.target_column_id, input.target_position, card.id)?;
        (input.target_position, closed + opened)
    };
    let sent_at = input.client_sent_at.unwrap_or(cx.now);
    let updated = cx.db.update_card_pos(
        input.target_column_id,
        new_pos,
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
    let detail = format!(
        "Moved \"{}\" from {} -> {} (pos {}, v{}, reindexed {})",
        card.title, from_col_name, target_col.name, new_pos, new_version, reindexed
    );
    let _audit_id = cx.db.insert_audit(card.team_id, card.board_id, card.id, cx.actor.id, &detail, cx.now)?;
    cx.jobs.jobs_dispatch_event(0, card.team_id, card.board_id, Some(card.id), "card.moved", &detail);

    Ok(Output {
        id: card.id,
        column_id: input.target_column_id,
        position: new_pos,
        version: new_version,
        reindexed,
    })
}
