pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(card) = cx.db.card_with_access(input.id, cx.actor.id)? else {
        return Err(Error::NotFound);
    };
    if card.role == "viewer" {
        return Err(Error::Forbidden);
    }
    let body = input.body.trim();
    if body.is_empty() {
        return Err(Error::Invalid("body: cannot be blank".to_string()));
    }
    let sent_at = input.client_sent_at.unwrap_or(cx.now);
    let comment_id = cx.db.insert_comment(card.team_id, card.id, cx.actor.id, body, cx.now, sent_at)?;
    let _touched = cx.db.touch_card(cx.now, sent_at, card.id)?;
    let detail = format!("Commented on \"{}\": {}", card.title, body);
    let _audit_id = cx.db.insert_audit(card.team_id, card.board_id, card.id, cx.actor.id, &detail, cx.now)?;
    cx.jobs.jobs_dispatch_event(0, card.team_id, card.board_id, Some(card.id), "card.commented", &detail);
    Ok(Output {
        id: comment_id,
        card_id: card.id,
        created_at: cx.now,
    })
}
