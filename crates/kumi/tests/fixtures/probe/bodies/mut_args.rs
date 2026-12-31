#[derive(Debug, Clone, Default)]
struct Tally {
    names: Vec<String>,
    total: i64,
    last: Option<String>,
}
impl Tally {
    fn add(&mut self, name: &str, by: i64, log: &mut Vec<String>) -> usize {
        self.names.push(name.to_string());
        bump(&mut self.total, by);
        self.last = Some(name.to_string());
        note(log, name);
        log.len()
    }
}
fn bump(n: &mut i64, by: i64) {
    *n += by;
}
fn note(log: &mut Vec<String>, name: &str) {
    if name.is_empty() {
        return;
    }
    log.push(format!("+{name}"));
}
fn twice(v: &mut Vec<String>) {
    note(v, "once");
    note(&mut *v, "again");
    for x in v.iter_mut() {
        x.push('!');
    }
}
fn take_last(v: &mut Vec<String>, into: &mut Option<String>) -> bool {
    match v.pop() {
        Some(x) => {
            *into = Some(x);
            true
        }
        None => false,
    }
}
fn collect_down(from: i64, found: &mut Vec<i64>, each: &mut impl FnMut(i64)) {
    for n in (0..from).rev() {
        found.push(n);
        each(n);
    }
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut log = Vec::new();
    let mut t = Tally::default();
    let mut sizes = Vec::new();
    for w in input.s.split(' ') {
        sizes.push(t.add(w, w.len() as i64, &mut log));
    }
    twice(&mut log);
    let mut got = None;
    let had = take_last(&mut log, &mut got);
    let mut found = Vec::new();
    let mut sum = 0i64;
    collect_down(input.b.clamp(0, 5), &mut found, &mut |n| sum += n);
    let mut grid = vec![vec!["a".to_string()], Vec::new()];
    note(&mut grid[1], "in the grid");
    bump(&mut t.total, 1000);
    Ok(Output { out: format!("{t:?} {log:?} {sizes:?} {had} {got:?} {found:?} {sum} {grid:?}"), n: t.total })
}
