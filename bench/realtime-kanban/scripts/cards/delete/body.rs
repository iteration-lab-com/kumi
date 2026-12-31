pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(card) = cx.db.card_with_access(input.id, cx.actor.id)? else {
        return Err(Error::NotFound);
    };
    if card.role != "admin" {
        return Err(Error::Forbidden);
    }
    let _removed = cx.db.delete_card(card.id)?;
    let _shifted = cx.db.close_gap(card.board_id, card.column_id, card.position)?;
    let detail = format!("Deleted card #{} \"{}\"", card.id, card.title);
    let _audit_id = cx.db.insert_audit(card.team_id, card.board_id, cx.actor.id, &detail, cx.now)?;
    cx.jobs.jobs_dispatch_event(0, card.team_id, card.board_id, None, "card.deleted", &detail);
    Ok(Output { deleted_id: card.id })
}
