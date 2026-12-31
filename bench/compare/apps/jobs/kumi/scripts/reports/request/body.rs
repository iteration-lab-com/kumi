pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if input.id != cx.actor.id {
        return Err(Error::NotFound);
    }
    let Some(account_id) = cx.db.account(input.id)? else { return Err(Error::NotFound) };
    let id = cx.db.insert_report(account_id, cx.now)?;
    cx.jobs.reports_compute(0, id);
    Ok(Output { id })
}
