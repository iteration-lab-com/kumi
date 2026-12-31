fn total(numbers: Vec<i64>) -> i64 {
    numbers.iter().sum()
}

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    // The type comes from the function the value is handed to two lines later. The compiler
    // reads that; the interpreter reads only a typed `let` and the Output, and says so.
    let digits = input.s.bytes().filter(|b| b.is_ascii_digit()).map(|b| (b - b'0') as i64).collect();
    let n = total(digits) + input.a;
    Ok(Output { out: input.s.clone(), n })
}
