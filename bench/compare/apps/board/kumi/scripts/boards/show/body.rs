pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(board) = cx.db.board(input.id)? else { return Err(Error::NotFound) };
    let tasks = cx.db.tasks(input.id)?;
    Ok(Output { board, tasks })
}
