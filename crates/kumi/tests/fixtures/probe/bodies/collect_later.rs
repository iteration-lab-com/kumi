pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    // Each `collect()` gets its type from a later line of this block: a `let` that names the
    // type and takes the value as it is, or the Output it is returned in.
    let digits = input.s.bytes().filter(|b| b.is_ascii_digit()).map(|b| (b - b'0') as i64).collect();
    let numbers: Vec<i64> = digits;
    let words = input.s.split(' ').map(|w| w.to_string()).collect();
    let words: Vec<String> = words;
    let pairs = words.iter().map(|w| (w.len(), w.clone())).collect();
    let by_len: BTreeMap<usize, String> = pairs;
    let letters = input.s.chars().filter(|c| c.is_alphabetic()).collect();
    let n = numbers.iter().sum::<i64>() + words.len() as i64 * 100 + by_len.len() as i64 * 10_000 + input.a;
    Ok(Output { out: letters, n })
}
