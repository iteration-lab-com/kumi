pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(access) = cx.db.board_access(input.id, cx.actor.id)? else {
        return Err(Error::NotFound);
    };
    if access.role == "viewer" {
        return Err(Error::Forbidden);
    }
    let cols = cx.db.board_columns(access.id)?;
    if cols.len() < 4 {
        return Err(Error::Invalid("board must have 4 columns".to_string()));
    }
    let c0 = cols[0].id;
    let c1 = cols[1].id;
    let c2 = cols[2].id;
    let c3 = cols[3].id;
    let sent_at = input.client_sent_at.unwrap_or(cx.now);
    let mode = input.mode.as_deref().unwrap_or("seed");

    let inserted = if mode == "reset" {
        let _c = cx.db.clear_cards(access.id)?;
        let _a = cx.db.clear_audit(access.id)?;
        let _w = cx.db.clear_webhooks(access.id)?;
        let n = cx.db.restore_starter(access.team_id, access.id, c0, c1, c2, c3, cx.now, sent_at)?;
        let _aid = cx.db.insert_audit(
            access.team_id,
            access.id,
            cx.actor.id,
            "board.reset",
            "Reset board to 16 starter ERP cards",
            cx.now,
        )?;
        n
    } else {
        let count = input.count.unwrap_or(10_000);
        let base_pos = cx.db.max_pos(access.id)?;
        let n = cx.db.bulk_seed(
            count,
            access.team_id,
            access.id,
            c0,
            c1,
            c2,
            c3,
            base_pos,
            cx.now,
            sent_at,
        )?;
        let detail = format!("Bulk-seeded {n} ERP stress-test cards (with FTS5 index)");
        let _aid = cx.db.insert_audit(access.team_id, access.id, cx.actor.id, "board.seeded", &detail, cx.now)?;
        n
    };
    let total_cards = cx.db.total_cards(access.id)?;
    Ok(Output { inserted, total_cards })
}
