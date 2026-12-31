pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    if let Some(actor) = &cx.actor
        && let Some(board_id) = cx.db.first_board(actor.id)?
    {
        return Err(Error::Redirect(format!("/boards/{board_id}")));
    }
    Err(Error::Redirect("/login".to_string()))
}
