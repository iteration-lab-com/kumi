pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    // The errors of the standard library say which error they are, when printed either way.
    let s = input.s.as_str();
    let whole = s.parse::<i64>();
    let small = s.trim().parse::<u8>();
    let cases = (
        "".parse::<i32>().map_err(|e| e.to_string()),
        "12x".parse::<i32>().map_err(|e| e.to_string()),
        "300".parse::<u8>().map_err(|e| e.to_string()),
        "-1".parse::<u8>().map_err(|e| e.to_string()),
        "-129".parse::<i8>().map_err(|e| e.to_string()),
        "+7".parse::<i64>().map_err(|e| e.to_string()),
        "yes".parse::<bool>().map_err(|e| e.to_string()),
        "ab".parse::<char>().map_err(|e| e.to_string()),
        "".parse::<char>().map_err(|e| e.to_string()),
    );
    let debugs = format!("{:?} {:?} {:?} {:?} {:?}", "".parse::<i32>(), "9x".parse::<u16>(), "70000".parse::<u16>(), "no".parse::<bool>(), "ab".parse::<char>());
    let narrow = (u8::try_from(input.b), u8::try_from(input.b + 250).map_err(|e| e.to_string()), i8::try_from(input.b * 4).is_ok());
    Ok(Output { out: format!("{:?} {:?} {:?} {debugs} {:?}", whole, small, cases, narrow), n: whole.unwrap_or(0) })
}
