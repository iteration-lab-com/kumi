type Counts = BTreeMap<String, i64>;
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Level {
    Low,
    High(i64),
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut counts = Counts::new();
    for w in input.s.split(' ') {
        *counts.entry(w.to_string()).or_insert(0) += 1;
    }
    let mut rows = vec![(true, input.a, Level::High(input.b)), (false, input.b, Level::Low), (true, input.b, Level::High(1)), (false, input.a, Level::High(2))];
    rows.sort_by(|x, y| y.0.cmp(&x.0).then_with(|| x.2.cmp(&y.2)).then(x.1.cmp(&y.1)));
    let pair = (input.a, input.s.as_str()).cmp(&(input.b, "m"));
    let some = input.t.as_deref().partial_cmp(&Some("m"));
    let same = input.t.eq(&None) || Some(3).ne(&Some(3));
    let c = 'b'.cmp(&'a').is_gt() && [1, 2].as_slice().le(&[1, 2, 3][..]);
    Ok(Output { out: format!("{counts:?} {rows:?} {pair:?} {some:?} {same} {c}"), n: counts.len() as i64 })
}
