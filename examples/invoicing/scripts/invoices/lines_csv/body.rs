pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(id) = cx.db.invoice(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    let mut csv = Csv::new();
    csv.row(&["description", "quantity", "unit price", "amount"]);
    for line in cx.db.lines(id)? {
        // Money as a spreadsheet reads it: no thousands separators, a dot for the decimals.
        let plain = |cents: i64| money(cents).replace(',', "");
        csv.row(&[&line.description, &line.quantity.to_string(), &plain(line.unit_price), &plain(line.amount)]);
    }
    Ok(Output { file: FileAnswer::csv(&format!("invoice-{id}.csv"), csv) })
}
