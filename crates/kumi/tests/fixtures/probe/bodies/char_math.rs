pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let c = input.s.chars().next().unwrap_or('a');
    let n = c as u32 as i64;
    let d = c.to_digit(10).map(|x| x as i64).unwrap_or(-1);
    let u: String = c.to_uppercase().collect();
    let b = (b'a' + (input.b.rem_euclid(26) as u8)) as char;
    Ok(Output { out: format!("{u}{b}{:?}", c), n: n + d })
}
