pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(report) = cx.db.report(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    Ok(Output { id: report.id, status: report.status, orders: report.orders, total: report.total })
}
