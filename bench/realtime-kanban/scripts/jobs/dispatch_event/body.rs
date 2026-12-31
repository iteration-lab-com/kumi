pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if cx.db.board_exists(input.board_id, input.team_id)?.is_none() {
        return Ok(Output {
            dispatch_id: 0,
            status: "skipped".to_string(),
        });
    }
    let attempts = cx.job.attempt() as i64;
    let id = cx.db.insert_dispatch(
        input.team_id,
        input.board_id,
        input.card_id,
        &input.event_type,
        &input.payload,
        attempts,
        cx.now,
    )?;
    Ok(Output {
        dispatch_id: id,
        status: "delivered".to_string(),
    })
}
