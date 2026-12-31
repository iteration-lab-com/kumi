fn low(n: i64) -> i64 {
    n.rem_euclid(5)
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let rand = &mut cx.rng;
    let part = |r: &mut Rng| -> i64 { r.range(0, 10) };
    let sum = part(rand) + part(rand);
    let add = |list: &mut Vec<i64>, n: i64| {
        if n > 0 {
            list.push(n);
        }
        list.len()
    };
    let mut all = Vec::new();
    let first = add(&mut all, low(input.b));
    add(&mut all, 7);
    let mut seen = 0;
    let mut count = |by: i64, into: &mut BTreeMap<String, i64>| {
        seen += 1;
        *into.entry(input.s.clone()).or_insert(0) += by;
    };
    let mut held = (BTreeMap::new(), 1);
    count(2, &mut held.0);
    count(3, &mut held.0);
    // The same name again, for something that is called with a value.
    let add = |a: i64| a + 1;
    let swap = |a: &mut i64, b: &mut i64| {
        let kept = *a;
        *a = *b;
        *b = kept;
    };
    let (mut x, mut y) = (add(1), low(input.b));
    swap(&mut x, &mut y);
    Ok(Output { out: format!("{sum} {all:?} {first} {held:?} {seen} {x} {y}"), n: sum })
}
