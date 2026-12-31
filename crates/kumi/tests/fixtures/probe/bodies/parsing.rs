pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let s = input.s.trim();
    let a = s.parse::<i64>();
    let b = s.parse::<u8>().ok();
    let c = format!("+{}", input.b).parse::<i64>().ok();
    let d = " 5".parse::<i64>().is_err();
    let e = s.parse::<i32>().map(|x| x.wrapping_mul(1000)).unwrap_or(-1);
    let f = s.parse::<bool>().ok();
    let g = s.parse::<usize>().unwrap_or_default();
    let h: Result<u16, _> = s.parse();
    let i = s.chars().filter(|c| c.is_ascii_digit()).collect::<String>().parse::<i64>().unwrap_or(0);
    let j = s.parse::<char>().ok();
    Ok(Output { out: format!("{:?} {:?} {:?} {d} {e} {:?} {g} {} {i} {:?}", a.is_ok(), b, c, f, h.is_ok(), j), n: a.unwrap_or(0).saturating_add(i) })
}
