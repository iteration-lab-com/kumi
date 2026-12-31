pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let t = input.t.clone();
    let a = t.as_deref().map(str::len).unwrap_or(0);
    let b = t.as_ref().filter(|x| x.len() > 2).map(|x| x.to_uppercase());
    let c = t.clone().and_then(|x| x.chars().next()).map(|ch| ch.is_alphabetic());
    let d = t.clone().or(Some("dflt".to_string())).unwrap_or_default();
    let e: Result<i64, String> = t.clone().ok_or("none".to_string()).map(|x| x.len() as i64);
    let f = e.clone().unwrap_or_else(|m| m.len() as i64);
    let g = input.s.parse::<i64>().ok().map(|n| n.saturating_mul(2));
    let h = t.is_some_and(|x| x.is_empty());
    Ok(Output { out: format!("{a} {:?} {:?} {d} {:?} {f} {:?} {h}", b, c, e, g), n: a as i64 })
}
