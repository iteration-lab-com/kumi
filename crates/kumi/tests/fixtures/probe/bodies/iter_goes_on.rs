/// What a method takes from an iterator in a variable is gone from it afterwards.
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut words = input.s.split(' ');
    let short = words.any(|w| w.len() < 3);
    let next = words.next();
    let mut nums = 0..input.b.max(3);
    let second = nums.nth(1);
    let even = nums.find(|n| n % 2 == 0);
    let left = nums.clone().count();
    let at = nums.position(|n| n > 40);
    let mut letters = input.s.chars();
    let dot = letters.find_map(|c| if c == '.' { Some(c.to_string()) } else { None });
    let all = letters.all(|c| c != 'd');
    let rest: String = letters.collect();
    let empty = nums.is_empty();
    let mut sum = 0i64;
    let mut each = [3i64, 4, 5].iter();
    for _ in 0..3 {
        if let Some(n) = each.next() {
            sum += n * 10 + each.next().copied().unwrap_or(1);
        }
    }
    Ok(Output { out: format!("{short} {next:?} {second:?} {even:?} {left} {at:?} {dot:?} {all} {rest:?} {empty}"), n: sum + nums.sum::<i64>() })
}
