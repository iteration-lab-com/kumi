pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut count = 0;
    let mut idx = 0;
    for c in input.s.chars() {
        if c == 'a' {
            count += 1;
        }
        idx = idx + 1;
    }
    let half = 7 / 2;
    let rem = 7 % 3;
    let neg = -7 / 2;
    Ok(Output { out: format!("{count} {idx} {half} {rem} {neg}"), n: count })
}
