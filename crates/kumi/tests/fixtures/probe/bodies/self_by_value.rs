#[derive(Debug, Clone, Copy, PartialEq)]
struct At {
    x: i64,
    y: i64,
}
impl At {
    fn moved(mut self, by: i64) -> At {
        self.x += by;
        self
    }
    fn go(&mut self, by: i64) -> i64 {
        self.y += by;
        self.y
    }
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut p = At { x: 1, y: 2 };
    let q = p.moved(input.b);
    let n = p.go(3);
    let mut list = vec![p, q];
    let mut at = 0;
    // What stands in the index runs once.
    let m = list[{
        at += 1;
        at - 1
    }]
    .go(10);
    Ok(Output { out: format!("{p:?} {q:?} {list:?} {m} {at}"), n })
}
