pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut v = vec![input.b, 2];
    if let Some(x) = v.get_mut(1) {
        *x = 9;
    }
    if let Some(x) = v.last_mut() {
        *x += 1;
    }
    if let Some(x) = v.first_mut() {
        *x -= 1;
    }
    let mut m: BTreeMap<String, i64> = BTreeMap::new();
    m.insert(input.s.clone(), 1);
    if let Some(x) = m.get_mut(&input.s) {
        *x += 5;
    }
    Ok(Output { out: format!("{:?} {:?}", v, m), n: v[1] })
}
