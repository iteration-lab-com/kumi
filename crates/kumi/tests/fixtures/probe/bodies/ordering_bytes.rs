pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let cfg = 1;
    let alloc = 2;
    let mut rows = vec![(input.a, cfg), (input.b, alloc), (input.a, 3), (0, 4)];
    rows.sort_by(|x, y| {
        if x.0 < y.0 { Ordering::Less }
        else if x.0 > y.0 { Ordering::Greater }
        else { Ordering::Equal }
    });
    let bytes = input.a.to_be_bytes().to_vec();
    let mut sum = 0i64;
    for byte in (input.b as i16).to_be_bytes().iter() {
        sum += *byte as i64;
    }
    let same = input.t.as_deref() == Some("xy");
    let diff = Some(Json::str(&input.s)) != Some(Json::str("xy"));
    let small = 254u8.to_be_bytes();
    let wide = u32::to_be_bytes(0x1234abcd);
    Ok(Output { out: format!("{rows:?} {bytes:?} {small:?} {wide:?} {same} {diff}"), n: sum })
}
