const LIMIT: i64 = 5;
const NAMES: [&str; 3] = ["x", "yy", "zyz"];

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let x = input.b;
    let x = x * 2;
    let y = {
        let x = x + 1;
        x * 10
    };
    let mut acc = Vec::new();
    for i in 0..10 {
        if i % 2 == 0 {
            continue;
        }
        if i > LIMIT + 2 {
            break;
        }
        let x = i * x;
        acc.push(x);
    }
    let mut count = 0;
    for name in NAMES {
        for (j, c) in name.chars().enumerate() {
            if c == 'y' {
                break;
            }
            count += j as i64 + 1;
        }
    }
    let label = if x > 10 {
        "big"
    } else if x > 0 {
        "small"
    } else {
        "none"
    };
    let n = helper(x, y);
    Ok(Output { out: format!("{x} {y} {acc:?} {count} {label}"), n })
}

fn helper(x: i64, y: i64) -> i64 {
    if x < 0 {
        return -1;
    }
    for k in 0..3 {
        if k == y {
            return k;
        }
    }
    let x = x % 7;
    x + y % 3
}
