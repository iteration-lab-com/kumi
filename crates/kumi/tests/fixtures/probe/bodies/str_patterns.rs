pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    // Looking for a text from the right is not looking from the left and turning the result
    // round: matches that overlap are found differently ("aaa" holds "aa" at 0 and at 1).
    let s = input.s.as_str();
    let fixed = "aaa.abab..a";
    let from_right: Vec<&str> = fixed.rsplit("aa").collect();
    let from_left: Vec<&str> = fixed.split("aa").collect();
    let ends = (fixed.trim_end_matches("ab"), "aaa".trim_end_matches("aa"), "aaa".trim_start_matches("aa"), "abab..".trim_end_matches(".."));
    let last = ("aaa".rfind("aa"), "aaa".rsplit_once("aa"), "aaa".split_once("aa"), "aaa".matches("aa").count());
    let empty: Vec<&str> = "héj".split("").collect();
    let replaced = ("aaa".replace("aa", "b"), "abc".replace("", "-"), "aaaa".replacen("aa", "b", 1), "x.y.z".splitn(2, '.').collect::<Vec<&str>>());
    let on_input = (
        s.rsplit(' ').collect::<Vec<&str>>(),
        s.rsplit("ab").collect::<Vec<&str>>(),
        s.trim_end_matches("ab"),
        s.trim_start_matches('a'),
        s.trim_matches('.'),
        s.strip_suffix("ab"),
        s.strip_prefix('a'),
        s.split_terminator('.').collect::<Vec<&str>>(),
        s.rfind('b'),
        s.ends_with("cd ab"),
    );
    Ok(Output {
        out: format!("{:?} {:?} {:?} {:?} {:?} {:?} {:?}", from_right, from_left, ends, last, empty, replaced, on_input),
        n: s.matches('a').count() as i64,
    })
}
