#[derive(Debug, Clone, PartialEq)]
struct Line {
    name: String,
    qty: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    Low,
    Mid,
    High,
}

struct Tally {
    count: i64,
    sum: i64,
}

impl Tally {
    fn new() -> Tally {
        Tally { count: 0, sum: 0 }
    }
    fn add(&mut self, n: i64) {
        self.count += 1;
        self.sum += n;
    }
    fn mean(&self) -> i64 {
        if self.count == 0 { 0 } else { self.sum / self.count }
    }
}

impl Level {
    fn of(n: i64) -> Level {
        if n < 3 {
            Level::Low
        } else if n < 10 {
            Level::Mid
        } else {
            Level::High
        }
    }
    fn label(self) -> &'static str {
        match self {
            Level::Low => "low",
            Level::Mid => "mid",
            Level::High => "high",
        }
    }
}

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let rows = cx.db.items(cx.actor.id)?;
    let mut lines: Vec<Line> = rows.iter().map(|r| Line { name: r.name.clone(), qty: r.qty }).collect();
    lines.push(Line { name: input.s.clone(), qty: input.b });
    lines.sort_by_key(|l| (l.qty, l.name.clone()));
    let mut tally = Tally::new();
    for l in &lines {
        tally.add(l.qty);
    }
    let level = Level::of(tally.mean());
    let same = lines.first() == lines.last();
    let higher = level > Level::Low;
    Ok(Output { out: format!("{:?} {} {level:?} {same} {higher} {:?}", lines, level.label(), lines.first()), n: tally.sum })
}
