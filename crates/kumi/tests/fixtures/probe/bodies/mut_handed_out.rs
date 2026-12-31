#[derive(Debug, Default)]
struct Shelf {
    by: BTreeMap<i64, Vec<i64>>,
}
impl Shelf {
    fn at(&mut self, k: i64) -> &mut Vec<i64> {
        self.by.entry(k).or_default()
    }
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut s = Shelf::default();
    s.at(1).push(input.b);
    s.at(1).push(2);
    Ok(Output { out: format!("{s:?}"), n: 0 })
}
