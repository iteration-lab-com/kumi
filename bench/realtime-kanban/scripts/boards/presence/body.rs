pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(access) = cx.db.board_access(input.id, cx.actor.id)? else {
        return Err(Error::NotFound);
    };
    let _upserted = cx.db.upsert_presence(
        access.id,
        input.session_key.trim(),
        cx.actor.id,
        &access.name,
        &access.avatar_color,
        input.active_card_id,
        cx.now,
    )?;
    let cutoff = cx.now.saturating_sub(35_000);
    let _pruned = cx.db.prune_stale(access.id, cutoff)?;
    let online = cx.db.count_online(access.id, cutoff)?;
    Ok(Output { online })
}
