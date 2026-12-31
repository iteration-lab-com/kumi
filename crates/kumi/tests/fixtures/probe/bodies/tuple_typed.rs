pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let t: (i32, u8) = (2_000_000_000, 250);
    let (a, b) = t;
    let q = a.wrapping_add(a);
    let r = b.wrapping_add(10);
    let v: Vec<u8> = vec![250, 251];
    let w = v[0].wrapping_add(v[1]);
    let o: Option<i32> = Some(2_000_000_000);
    let z = o.map(|x| x.wrapping_mul(2)).unwrap_or(0);
    let _ = input;
    Ok(Output { out: format!("{q} {r} {w} {z}"), n: 0 })
}
