enum Shape {
    Dot,
    Line(i64),
    Rect { w: i64, h: i64 },
}

fn area(s: &Shape) -> i64 {
    match s {
        Shape::Dot => 0,
        Shape::Line(len) => *len,
        Shape::Rect { w, h } => w * h,
    }
}

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let b = input.b;
    let kind = match b {
        ..=-1 => "neg",
        0 => "zero",
        1 | 2 | 3 => "few",
        n if n % 2 == 0 => "even",
        11..=19 => "teens",
        _ => "odd",
    };
    let shape = match (b % 3, input.t.as_deref()) {
        (0, _) => Shape::Dot,
        (1, Some(t)) => Shape::Line(t.len() as i64),
        (1, None) => Shape::Line(1),
        (_, other) => Shape::Rect { w: b, h: other.map(|t| t.len() as i64).unwrap_or(2) },
    };
    let word = match input.s.as_str() {
        "" => "empty",
        "a" | "b" => "letter",
        s if s.starts_with('Z') => "zed",
        _ => "other",
    };
    let first = match input.s.chars().next() {
        Some(c @ 'a'..='z') => format!("lower {c}"),
        Some(c) if c.is_ascii_digit() => format!("digit {c}"),
        Some(_) => "sym".to_string(),
        None => "none".to_string(),
    };
    let is_line = matches!(shape, Shape::Line(n) if n > 0);
    let Some(t) = input.t.as_deref() else {
        return Ok(Output { out: format!("{kind} {word} {first} {is_line}"), n: area(&shape) });
    };
    let both = if let Some(c) = t.chars().next()
        && c.is_alphabetic()
        && b > 0
    {
        1
    } else {
        0
    };
    Ok(Output { out: format!("{kind} {word} {first} {is_line} {t} {both}"), n: area(&shape) + both })
}
