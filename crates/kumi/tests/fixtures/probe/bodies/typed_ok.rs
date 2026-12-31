pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let n = input.s.parse::<i64>().unwrap_or(input.b);
    let name: String = input.t.clone().unwrap_or_default();
    let letters: String = input.s.chars().filter(|c| c.is_alphabetic()).collect();
    let digits: Vec<u32> = input.s.chars().filter_map(|c| c.to_digit(10)).collect();
    let sum: u32 = digits.iter().sum();
    let parsed: Result<Vec<i64>, _> = input.s.split(',').map(|p| p.trim().parse::<i64>()).collect();
    let ok_count = parsed.as_ref().map(|v| v.len()).unwrap_or(0);
    let wide: i64 = sum.into();
    let small = u8::try_from(input.b).unwrap_or(255);
    let big = i64::from(small) + i64::from(sum);
    Ok(Output { out: format!("{letters}|{name}|{digits:?}|{ok_count}|{small}"), n: n.saturating_add(wide + big) })
}
