pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    // The type written for a closure's answer is all that says what is collected here.
    let words = |s: &str| -> Vec<String> { s.split(' ').filter(|w| !w.is_empty()).map(|w| w.to_string()).collect() };
    let letters = |s: &str| -> BTreeSet<char> {
        if s.is_empty() {
            return s.chars().rev().collect();
        }
        s.chars().filter(|c| c.is_alphanumeric()).collect()
    };
    let small = |n: i64| -> u8 { if n > 3 { 200 } else { 7 } };
    let half = |n: i64| -> f64 { (n % 100) as f64 / 2.0 };
    let maybe = |n: i64| -> Option<i64> { (n % 2 == 0).then_some(1) };
    let kind = |n: i64| -> Result<i32, Error> {
        let n: i32 = i32::try_from(n % 100).map_err(|_| Error::Forbidden)?;
        Ok(n)
    };
    let text = Json::Arr(words(&input.s).into_iter().map(Json::Str).collect()).to_text();
    Ok(Output {
        out: format!("{} {:?} {} {} {:?} {:?} {text}", words(&input.s).len(), letters(&input.s), small(input.b).wrapping_add(100), half(input.b), maybe(input.b), kind(input.b)?),
        n: 0,
    })
}
