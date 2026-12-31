pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let rows = cx.db.items(cx.actor.id)?;
    let mut names: Vec<String> = rows.iter().map(|r| r.name.clone()).collect();
    names.push(input.s.clone());
    names.sort();
    names.dedup();
    let mut by_len = names.clone();
    // Stable: names of equal length keep their order.
    by_len.sort_by_key(|n| n.len());
    by_len.reverse();
    let shortest = names.iter().min_by_key(|n| n.len()).cloned().unwrap_or(String::new());
    let longest = names.iter().max_by_key(|n| n.len()).cloned().unwrap_or(String::new());
    let mut qtys: Vec<i64> = rows.iter().map(|r| r.qty).collect();
    qtys.retain(|q| *q != input.b);
    qtys.truncate(3);
    qtys.insert(0, input.b);
    let popped = qtys.pop();
    qtys.extend(vec![7, 7]);
    qtys.swap(0, 1);
    let removed = qtys.remove(0);
    // Largest first, then by name; and the first of the last.
    let mut down: Vec<(i64, String)> = rows.iter().map(|r| (r.qty, r.name.clone())).collect();
    down.sort_by_key(|(q, name)| (Reverse(*q), name.clone()));
    let first = rows.iter().max_by_key(|r| (r.qty, Reverse(r.id))).map(|r| r.id);
    let turned = Reverse(1) > Reverse(2) && Reverse("a") == Reverse("a");
    let small = names.iter().filter(|n| n.as_str() < "m").count();
    Ok(Output { out: format!("{names:?} {by_len:?} {shortest} {longest} {qtys:?} {popped:?} {small} {down:?} {first:?} {turned}"), n: removed })
}
