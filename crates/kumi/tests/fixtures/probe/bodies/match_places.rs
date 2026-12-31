pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let s = &input.s;
    let by_text: Vec<(usize, &str)> = s.match_indices("aa").collect();
    let by_char: Vec<usize> = s.match_indices('e').map(|(i, _)| i).collect();
    let by_test: Vec<(usize, String)> = s.match_indices(|c: char| c.is_ascii_digit()).map(|(i, m)| (i, m.to_string())).collect();
    let by_list: Vec<(usize, &str)> = s.match_indices(['a', ' ']).collect();
    let back: Vec<(usize, &str)> = s.rmatch_indices("aa").collect();
    let back_test: Vec<(usize, &str)> = s.rmatch_indices(char::is_whitespace).collect();
    // The first `aa` with something before it that is no letter.
    let cut = s.match_indices("aa").map(|(i, _)| i).find(|&i| i == 0 || !s[..i].ends_with(char::is_alphabetic));
    Ok(Output { out: format!("{by_text:?} {by_char:?} {by_test:?} {by_list:?} {back:?} {back_test:?} {cut:?}"), n: 0 })
}
