pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let mut counts = BTreeMap::<u8, i64>::new();
    let mut calls = 0;
    for byte in input.s.bytes().chain([65, 65]) {
        *counts.entry(byte).or_insert({
            calls += 1;
            0
        }) += 1;
    }
    let folded = input.s.as_bytes().eq_ignore_ascii_case(input.s.to_ascii_uppercase().as_bytes());
    let xs = [(input.a, 0), (input.b, 1), (input.a, 2)];
    let lo = xs.iter().min_by(|a, b| a.0.cmp(&b.0));
    let hi = xs.iter().max_by(|a, b| a.0.cmp(&b.0));
    let num = Json::from(input.a).as_f64();
    Ok(Output { out: format!("{counts:?} {folded} {lo:?} {hi:?} {num:?}"), n: calls })
}
