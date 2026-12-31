pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let day: i64 = 24 * 60 * 60 * 1000;
    let later = cx.now + 7 * 24 * 60 * 60 * 1000;
    let before = 30 * 60 * 1000 + cx.now;
    let mut total = input.b;
    total += 1000 * 1000;
    total = total - 3 * 500;
    let over = input.b > 2 * 30;
    let neg = -5 * 60 + input.b;
    let w: u8 = 10 * 20;
    let x: i32 = -(40000 * 50000 / 1000);
    Ok(Output { out: format!("{day} {later} {before} {over} {neg} {w} {x}"), n: total })
}
