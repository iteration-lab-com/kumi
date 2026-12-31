pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let xs = vec![5i64, 3, 8, 1, 9, 2];
    let mut mapped = Vec::new();
    let mut filtered = Vec::new();
    // Adapters run one item at a time, and only as far as `take` asks.
    let picked: Vec<i64> = xs
        .iter()
        .map(|x| {
            mapped.push(*x);
            x * 2
        })
        .filter(|x| {
            filtered.push(*x);
            *x > 5
        })
        .take(2)
        .collect();
    let mut probes = 0;
    let found = xs.iter().any(|x| {
        probes += 1;
        *x == 8
    });
    let mut looked = 0;
    let first_big = xs
        .iter()
        .find(|x| {
            looked += 1;
            **x > 6
        })
        .copied()
        .unwrap_or(0);
    let limit = input.b.clamp(0, 6) as usize;
    let mut touched = 0;
    let partial: Vec<i64> = xs
        .iter()
        .take_while(|x| {
            touched += 1;
            **x != 1
        })
        .skip(1)
        .step_by(2)
        .take(limit)
        .copied()
        .collect();
    Ok(Output { out: format!("{picked:?} {mapped:?} {filtered:?} {probes} {found} {looked} {first_big} {touched} {partial:?}"), n: picked.iter().sum() })
}
