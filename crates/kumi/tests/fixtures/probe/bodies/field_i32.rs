struct P {
    x: i32,
    y: u8,
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let p = P { x: 2_000_000_000, y: 250 };
    let q = p.x.wrapping_add(p.x);
    let r = p.y.wrapping_add(10);
    let s = p.x.checked_add(p.x);
    let _ = input;
    Ok(Output { out: format!("{q} {r} {:?}", s), n: 0 })
}
