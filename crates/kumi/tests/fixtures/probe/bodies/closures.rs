pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let base = input.b;
    let add = |x: i64| x + base;
    let mut total = 0i64;
    let xs = vec![1i64, 2, 3, 4, 5];
    xs.iter().for_each(|x| total += add(*x));
    let mut seen: Vec<i64> = Vec::new();
    let kept: Vec<i64> = xs
        .iter()
        .copied()
        .filter(|x| {
            seen.push(*x);
            x % 2 == 1
        })
        .collect();
    let compose = |x: i64| add(add(x));
    let out = format!("{total} {seen:?} {kept:?} {}", compose(1));
    Ok(Output { out, n: total })
}
