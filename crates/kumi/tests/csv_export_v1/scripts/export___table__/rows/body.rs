// How many rows one request answers. The query fetches one more (LIMIT 501): keep the two together.
const PIECE: usize = 500;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let after = input.after.unwrap_or(0);
    let mut found = cx.db.piece(cx.actor.id, after)?;
    let next = if found.len() > PIECE { found.get(PIECE - 1).map(|r| r.id) } else { None };
    found.truncate(PIECE);
    let mut csv = String::new();
    if input.after.is_none() {
        // The line of column names, once, at the beginning of the file.
        let mut line = String::from("id");
        cell(&mut line, "__column__");
        csv.push_str(&line);
        csv.push_str("\r\n");
    }
    for r in &found {
        let mut line = r.id.to_string();
        cell(&mut line, &r.__column__);
        csv.push_str(&line);
        csv.push_str("\r\n");
    }
    Ok(Output { csv, rows: found.len() as i64, next })
}

/// One more cell on a line: a comma, then the value as CSV takes it (RFC 4180).
///
/// A value with a comma, a quote, a line break or a space at either end is put in quotes,
/// and a quote inside it is written twice.
///
/// Before that, the value is made harmless for a spreadsheet. A cell that begins with `=`,
/// `+`, `-`, `@`, a tab or a carriage return is taken for a formula by Excel, LibreOffice
/// and Google Sheets, and a formula in a file someone else's text ended up in can read other
/// cells and send them away. Such a value gets an apostrophe in front, which makes it text.
/// A plain negative number (`-5`, `-0.25`) is left as it is: it is a number, and no formula.
fn cell(line: &mut String, value: &str) {
    line.push(',');
    let plain_number = value.strip_prefix('-').is_some_and(|rest| {
        !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit() || c == '.') && rest.chars().filter(|c| *c == '.').count() <= 1 && !rest.starts_with('.') && !rest.ends_with('.')
    });
    let formula = value.starts_with(['=', '+', '-', '@', '\t', '\r']) && !plain_number;
    let guarded = if formula { format!("'{value}") } else { value.to_string() };
    let quote = guarded.contains([',', '"', '\n', '\r']) || guarded.starts_with(' ') || guarded.ends_with(' ');
    if quote {
        line.push('"');
        line.push_str(&guarded.replace('"', "\"\""));
        line.push('"');
    } else {
        line.push_str(&guarded);
    }
}
