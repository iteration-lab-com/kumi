// The most rows one file holds. The query fetches one more (LIMIT 50001): keep the two
// together, and `max_bytes` under [output] file large enough for that many rows.
const ROWS: usize = 50000;

pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let found = cx.db.rows(cx.actor.id)?;
    if found.len() > ROWS {
        // More than one answer should hold in memory: see the README, "A table too large for one file".
        return Err(Error::Invalid(format!("__table__: more than {ROWS} rows, which is more than one file holds")));
    }
    // `Csv` writes each cell as CSV takes it (RFC 4180) and puts an apostrophe before one a
    // spreadsheet would run as a formula. Write every cell through it: never with format!.
    let mut csv = Csv::new();
    // The line of column names, once, at the beginning of the file.
    let mut names: Vec<&str> = vec!["id"];
    names.push("__column__");
    csv.row(&names);
    for r in &found {
        let id = r.id.to_string();
        let mut cells: Vec<&str> = vec![&id];
        cells.push(&r.__column__);
        csv.row(&cells);
    }
    Ok(Output { file: FileAnswer::csv("__table__.csv", csv) })
}
