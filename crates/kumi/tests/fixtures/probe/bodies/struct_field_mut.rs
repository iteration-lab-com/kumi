#[derive(Debug, Clone)]
struct Bag {
    items: Vec<i64>,
    total: i64,
}
impl Bag {
    fn add(&mut self, x: i64) {
        self.items.push(x);
        self.total += x;
    }
    fn head_mut(&mut self) -> Option<&mut i64> {
        self.items.first_mut()
    }
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut b = Bag { items: Vec::new(), total: 0 };
    b.add(input.b);
    b.add(2);
    if let Some(x) = b.head_mut() {
        *x = 50;
    }
    let c = b.clone();
    b.items[1] += 1;
    Ok(Output { out: format!("{:?} {:?}", b, c), n: b.total })
}
