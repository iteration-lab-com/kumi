pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let rows = cx.db.items(cx.actor.id)?;
    let mut by_first: BTreeMap<char, i64> = BTreeMap::new();
    for r in &rows {
        let key = r.name.chars().next().unwrap_or('?');
        *by_first.entry(key).or_insert(0) += r.qty;
    }
    let mut seen: HashSet<String> = HashSet::new();
    let mut dup = 0;
    for w in input.s.split(' ') {
        if !seen.insert(w.to_string()) {
            dup += 1;
        }
    }
    let mut cache: HashMap<i64, String> = HashMap::new();
    cache.insert(input.b, input.s.clone());
    let hit = cache.get(&input.b).cloned().unwrap_or(String::new());
    let listed: Vec<String> = by_first.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let biggest = by_first.values().copied().max().unwrap_or(0);
    Ok(Output { out: format!("{listed:?} {dup} {hit} {} {}", seen.len(), by_first.contains_key(&'w')), n: biggest })
}
