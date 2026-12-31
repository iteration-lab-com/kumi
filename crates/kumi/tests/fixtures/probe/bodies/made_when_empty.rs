#[derive(Default, Debug)]
struct Day {
    counts: Option<BTreeMap<String, [i64; 2]>>,
    note: Option<String>,
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let mut d = Day::default();
    for w in input.s.split(' ') {
        let c = d.counts.get_or_insert_with(BTreeMap::new).entry(w.to_string()).or_insert([0, 0]);
        c[0] += 1;
        c[1] += w.len() as i64;
    }
    let mut made = 0;
    for _ in 0..2 {
        d.note
            .get_or_insert_with(|| {
                made += 1;
                "n".to_string()
            })
            .push('!');
    }
    let mut n = None;
    *n.get_or_insert(input.b % 10) += 1;
    let kept = n.get_or_insert(99);
    *kept += 1;
    let order = 2.cmp(&3);
    let rank = if input.b > 0 { 0 } else { 1 };
    Ok(Output { out: format!("{d:?} {made} {n:?} {order:?} {:?} {}", rank.cmp(&1), rank.eq(&0)), n: 0 })
}
