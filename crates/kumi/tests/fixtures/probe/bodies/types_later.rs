#[derive(Debug, Default, Clone, PartialEq)]
struct Part {
    name: String,
    size: u16,
    tags: Vec<String>,
    seen: BTreeMap<String, usize>,
    note: Option<String>,
}
fn parts(s: &str) -> Vec<Part> {
    s.split(' ').map(|w| Part { name: w.to_string(), size: w.len().try_into().unwrap_or_default(), ..Default::default() }).collect()
}
fn widest(list: &[Part]) -> u16 {
    let mut most = 0;
    for p in list {
        if p.size > most {
            most = p.size;
        }
    }
    most
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut list = parts(&input.s);
    // The type of each comes from a line further down.
    let mut count = Default::default();
    let mut letters = input.s.chars().filter(|c| c.is_alphabetic()).collect();
    let upper = input.s.split(' ').map(|w| w.to_uppercase()).collect();
    let limit = input.s.len().to_string().parse().unwrap_or(3);
    let mut empty = Vec::new();
    for p in &mut list {
        if p.name.len() > 1 {
            count = p.name.len();
        }
        p.tags.push(p.name.chars().rev().collect());
        *p.seen.entry(p.name.clone()).or_default() += 300;
        empty.push(p.size);
    }
    letters = shorten(letters, limit);
    let set: BTreeSet<_> = empty.iter().copied().collect();
    let first: Option<&Part> = list.first();
    let wide: i64 = widest(&list).into();
    let label: String = first.map(|p| p.name.as_str()).unwrap_or_default().into();
    Ok(Output { out: format!("{letters} {} {count} {set:?} {label} {:?}", join(upper), list), n: wide * 1000 })
}
fn shorten(s: String, to: usize) -> String {
    s.chars().take(to).collect()
}
fn join(v: Vec<String>) -> String {
    v.join("+")
}
