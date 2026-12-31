pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    let statuses = cx.db.statuses()?;
    let invoices = statuses.iter().map(|s| s.invoices).sum();
    let total = statuses.iter().map(|s| s.total).sum();
    Ok(Output { statuses, invoices, total })
}
