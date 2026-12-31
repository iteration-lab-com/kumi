pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let items = cx.db.items(cx.actor.id)?;
    let qtys: Vec<i64> = items.iter().map(|i| i.qty).collect();
    let total: i64 = qtys.iter().sum();
    let evens = qtys.iter().filter(|q| **q % 2 == 0).count();
    let biggest = qtys.iter().max().copied().unwrap_or(0);
    let smallest = items.iter().map(|i| i.qty).min().unwrap_or(0);
    let pos = qtys.iter().position(|q| *q > input.b);
    let any = items.iter().any(|i| i.name.contains(input.s.as_str()));
    let all = qtys.iter().all(|q| *q >= 0);
    let folded = qtys.iter().fold(0i64, |acc, q| acc * 3 + q % 7);
    let pairs: Vec<(usize, &str)> = items.iter().enumerate().map(|(i, it)| (i, it.name.as_str())).collect();
    let zipped: Vec<i64> = qtys.iter().zip(qtys.iter().skip(1)).map(|(x, y)| x - y).collect();
    let rev: Vec<i64> = qtys.iter().rev().take(2).copied().collect();
    let chained = qtys.iter().chain(rev.iter()).count();
    let flat: Vec<char> = items.iter().flat_map(|i| i.name.chars().take(2)).collect();
    let notes: Vec<String> = items.iter().filter_map(|i| i.note.clone()).collect();
    let longest = items.iter().max_by_key(|i| i.name.len()).map(|i| i.name.clone()).unwrap_or(String::new());
    let out = format!("{total} {evens} {biggest} {smallest} {pos:?} {any} {all} {folded} {pairs:?} {zipped:?} {rev:?} {chained} {flat:?} {notes:?} {longest}");
    Ok(Output { out, n: total })
}
