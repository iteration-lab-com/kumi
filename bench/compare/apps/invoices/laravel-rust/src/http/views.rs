/// Integer cents as `1,234.50`, for `{{ cents|money }}`.
pub fn money(cents: i64) -> String {
    let units = (cents.unsigned_abs() / 100).to_string();
    let mut out = String::with_capacity(units.len() + units.len() / 3 + 4);
    if cents < 0 {
        out.push('-');
    }
    for (i, digit) in units.chars().enumerate() {
        if i > 0 && (units.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out.push_str(&format!(".{:02}", cents.unsigned_abs() % 100));
    out
}
