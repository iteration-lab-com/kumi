pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(account_id) = cx.db.report(input.report_id)? else { return Ok(Output { done: false }) };
    let totals = cx.db.totals(account_id)?;
    cx.db.finish(totals.orders, totals.total, cx.now, input.report_id)?;
    Ok(Output { done: true })
}
