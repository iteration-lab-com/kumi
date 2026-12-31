pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut m: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    for (i, w) in input.s.split(|c: char| c == ' ' || c == '.').enumerate() {
        let mut at = m.remove(w).unwrap_or(Vec::new());
        at.push(i as i64 + input.b);
        m.insert(w.to_string(), at);
    }
    let mut counts: BTreeMap<char, i64> = BTreeMap::new();
    for c in input.s.chars() {
        *counts.entry(c).or_insert(0) += 1;
    }
    let top = counts.iter().max_by_key(|(_, n)| **n).map(|(c, n)| (*c, *n));
    let firsts: Vec<String> = m.keys().take(2).cloned().collect();
    let sum: i64 = m.values().flatten().sum();
    let removed = m.remove("ab").map(|v| v.len());
    let has = m.contains_key("cd");
    let mut set: BTreeSet<i64> = m.values().flatten().copied().collect();
    set.insert(input.b);
    let had = !set.insert(input.b);
    let range: Vec<i64> = set.iter().copied().filter(|x| *x > 2).collect();
    Ok(Output { out: format!("{:?} {:?} {:?} {:?} {has} {had} {:?} {:?} {:?}", m, top, firsts, removed, range, set.first(), counts.len()), n: sum })
}
