//! CSV that a spreadsheet opens and that cannot attack whoever opens it.
//!
//! A script that answers a file (`[output] file = { types = ["text/csv"], .. }`) writes its
//! rows with [`Csv`]:
//!
//! ```text
//! let mut csv = Csv::new();
//! csv.row(&["id", "customer", "total"]);
//! csv.row(&[&inv.id.to_string(), &inv.customer, &money(inv.total)]);
//! Ok(Output { file: FileAnswer::csv("invoices.csv", csv) })
//! ```
//!
//! - **RFC 4180**: cells separated by commas, lines ended by CR LF, a cell with a comma, a
//!   quote, a line break or a space at either end in quotes, a quote inside written twice.
//! - **No cell is a formula.** A cell that begins with `=`, `+`, `-`, `@`, a tab or a
//!   carriage return is run as a formula by Excel, LibreOffice and Google Sheets, and a
//!   formula in a file that someone else's text ended up in can read the other cells and
//!   send them away. Such a cell gets an apostrophe in front, which makes it text. A plain
//!   negative number (`-5`, `-0.25`) is left as it is: it is a number, and no formula.

/// A CSV file being written, row by row.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Csv {
    text: String,
    rows: usize,
}

impl Csv {
    pub fn new() -> Csv {
        Csv::default()
    }

    /// One more line: the cells in order. Every row should have as many cells as the first.
    pub fn row(&mut self, cells: &[&str]) -> &mut Csv {
        for (i, value) in cells.iter().enumerate() {
            if i > 0 {
                self.text.push(',');
            }
            cell(&mut self.text, value);
        }
        self.text.push_str("\r\n");
        self.rows += 1;
        self
    }

    /// How many rows were written, the line of column names included.
    pub fn rows(&self) -> usize {
        self.rows
    }

    /// The file's text as written so far.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The file's text, with the mark in front that tells Excel it is UTF-8.
    pub fn into_text(self) -> String {
        let mut out = String::with_capacity(self.text.len() + 3);
        out.push('\u{feff}');
        out.push_str(&self.text);
        out
    }
}

/// One cell as CSV takes it, made harmless for a spreadsheet first (the module's text).
pub fn cell(line: &mut String, value: &str) {
    let plain_number = value.strip_prefix('-').is_some_and(|rest| {
        !rest.is_empty()
            && rest.chars().all(|c| c.is_ascii_digit() || c == '.')
            && rest.chars().filter(|c| *c == '.').count() <= 1
            && !rest.starts_with('.')
            && !rest.ends_with('.')
    });
    let formula = value.starts_with(['=', '+', '-', '@', '\t', '\r']) && !plain_number;
    let quote = value.contains([',', '"', '\n', '\r']) || value.starts_with(' ') || value.ends_with(' ');
    if quote {
        line.push('"');
    }
    if formula {
        line.push('\'');
    }
    if quote {
        line.push_str(&value.replace('"', "\"\""));
        line.push('"');
    } else {
        line.push_str(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(value: &str) -> String {
        let mut s = String::new();
        cell(&mut s, value);
        s
    }

    #[test]
    fn cells_are_quoted_as_rfc_4180_says() {
        for (value, want) in [
            ("", ""),
            ("plain", "plain"),
            ("two words", "two words"),
            ("a,b", "\"a,b\""),
            ("say \"hi\"", "\"say \"\"hi\"\"\""),
            ("line\nbreak", "\"line\nbreak\""),
            ("line\r\nbreak", "\"line\r\nbreak\""),
            (" padded", "\" padded\""),
            ("padded ", "\"padded \""),
            ("caf\u{e9} \u{2713}", "caf\u{e9} \u{2713}"),
            ("12.50", "12.50"),
        ] {
            assert_eq!(one(value), want, "{value:?}");
        }
    }

    #[test]
    fn no_cell_is_a_formula() {
        for (value, want) in [
            ("=1+1", "'=1+1"),
            ("=HYPERLINK(\"http://x\",\"y\")", "\"'=HYPERLINK(\"\"http://x\"\",\"\"y\"\")\""),
            ("+1", "'+1"),
            ("@SUM(A1)", "'@SUM(A1)"),
            ("-1+2", "'-1+2"),
            ("-", "'-"),
            ("--5", "'--5"),
            ("-.5", "'-.5"),
            ("-5.", "'-5."),
            ("-1.2.3", "'-1.2.3"),
            ("\tx", "'\tx"),
            ("\rx", "\"'\rx\""),
            ("=a,b", "\"'=a,b\""),
            // A negative number is a number.
            ("-5", "-5"),
            ("-0.25", "-0.25"),
            ("-1200", "-1200"),
            // Only the beginning counts.
            ("a=b", "a=b"),
            ("1+1", "1+1"),
            ("x@y.example", "x@y.example"),
        ] {
            assert_eq!(one(value), want, "{value:?}");
        }
    }

    #[test]
    fn rows_end_in_cr_lf_and_the_file_begins_with_the_mark() {
        let mut csv = Csv::new();
        csv.row(&["id", "name"]).row(&["1", "Ada, Countess"]).row(&[]);
        assert_eq!(csv.text(), "id,name\r\n1,\"Ada, Countess\"\r\n\r\n");
        assert_eq!(csv.rows(), 3);
        assert_eq!(csv.clone().into_text(), "\u{feff}id,name\r\n1,\"Ada, Countess\"\r\n\r\n");
    }
}
