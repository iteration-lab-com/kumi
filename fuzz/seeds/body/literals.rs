pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let a = r#"x " y"#; let b = b'; /* /* */ */ let c = '; // "
    for i in 0..3 { let _ = i; }
    Ok(Output { id: a.len() as i64 + b as i64 + c as i64 })
}
