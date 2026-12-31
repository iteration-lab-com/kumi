#[derive(Debug, Clone, PartialEq)]
enum Shape {
    Dot(u8, i32),
    Box { w: u16, h: i8 },
}
#[derive(Debug)]
struct Pair(u8, i64);
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let d = Shape::Dot(250, 2_000_000_000);
    let b = Shape::Box { w: 65000, h: -100 };
    let p = Pair(250, 5);
    let x = match &d {
        Shape::Dot(a, c) => format!("{} {}", a.wrapping_add(10), c.wrapping_add(*c)),
        Shape::Box { .. } => String::new(),
    };
    let y = match &b {
        Shape::Box { w, h } => format!("{} {}", w.wrapping_add(1000), h.wrapping_sub(100)),
        Shape::Dot(..) => String::new(),
    };
    let z = p.0.wrapping_add(p.0) as i64 + p.1 + input.b;
    Ok(Output { out: format!("{x} {y} {:?}", p), n: z })
}
