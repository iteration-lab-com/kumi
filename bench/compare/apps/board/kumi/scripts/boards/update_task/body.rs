pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if input.status.is_none() && input.title.is_none() {
        return Err(Error::Invalid("give a status, a title or both".to_string()));
    }
    let Some(task) = cx.db.task(input.task_id, input.id)? else { return Err(Error::NotFound) };
    let status = input.status.unwrap_or(task.status);
    let title = input.title.unwrap_or(task.title);
    cx.db.update_task(&status, &title, input.task_id)?;
    let version = cx.db.next_version(input.id)?;
    Ok(Output { id: input.task_id, status, title, version })
}
