fn first<T: Clone>(v: &[T]) -> Option<T> {
    v.first().cloned()
}
fn largest<'a, T, F>(v: &'a [T], by: F) -> Option<&'a T>
where
    F: Fn(&T) -> i64,
{
    let mut best: Option<&'a T> = None;
    for x in v {
        if best.is_none_or(|b| by(x) > by(b)) {
            best = Some(x);
        }
    }
    best
}
fn pairs<K: Ord + Clone, V: Clone>(keys: &[K], v: V) -> BTreeMap<K, V> {
    keys.iter().map(|k| (k.clone(), v.clone())).collect()
}
struct Words<'a> {
    all: Vec<&'a str>,
}
impl<'a> Words<'a> {
    fn of(s: &'a str) -> Words<'a> {
        Words { all: s.split(' ').collect() }
    }
    fn longest(&self) -> Option<&&'a str> {
        largest(&self.all, |w| w.len() as i64)
    }
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let words = Words::of(&input.s);
    let text = format!("{:?} {:?} {:?}", first(&words.all), words.longest(), first(&[input.b, 7]));
    let counts = pairs::<_, i64>(&[2u8, 1], 0);
    Ok(Output { out: format!("{text} {counts:?}"), n: first(&[input.b]).unwrap_or(0) })
}
