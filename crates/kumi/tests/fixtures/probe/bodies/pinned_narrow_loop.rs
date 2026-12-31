pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut t = 1;
    for _ in 0..input.b.clamp(0, 9) {
        t = t * 2;
    }
    let small: u8 = if input.b > 100 { t } else { 1 };
    Ok(Output { out: format!("{small}"), n: 0 })
}
