#[derive(Debug, Clone)]
struct Row {
    key: String,
    n: i64,
    more: Option<Vec<i64>>,
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut rows: Vec<Row> = Vec::new();
    for w in input.s.split(' ') {
        if let Some(r) = rows.iter_mut().find(|r| r.key == w) {
            r.n += 1;
            continue;
        }
        rows.push(Row { key: w.to_string(), n: 1, more: None });
    }
    for (i, r) in rows.iter_mut().enumerate() {
        r.n += i as i64 * 10;
        r.more = Some(vec![r.n]);
        if let Some(more) = r.more.as_mut() {
            more.push(input.b);
        }
    }
    for r in &mut rows {
        r.key.push('.');
    }
    if let Some(r) = rows.last_mut() {
        let more = &mut r.more;
        *more = None;
    }
    let mut by: BTreeMap<String, i64> = rows.iter().map(|r| (r.key.clone(), r.n)).collect();
    for (k, n) in by.iter_mut() {
        *n += k.len() as i64;
    }
    for n in by.values_mut() {
        *n *= 2;
    }
    let mut pair = (vec![1i64], input.b);
    let (list, count) = &mut pair;
    list.push(*count);
    *count += 5;
    let mut nums = vec![3i64, 1, 2];
    nums.iter_mut().for_each(|x| *x *= 7);
    for (x, y) in nums.iter_mut().zip([10i64, 20]) {
        *x += y;
    }
    for x in nums.iter_mut().rev().skip(1) {
        *x += 1;
    }
    let Some(top) = nums.first_mut() else { return Err(Error::Bad) };
    *top = 0;
    if let (Some(low), Some(high)) = (nums.first().copied(), nums.last_mut()) {
        *high += 100 + low;
    }
    let mut table = vec![Some(1i64), None];
    for cell in table.iter_mut() {
        match cell {
            Some(n) => *n += 1,
            None => *cell = Some(0),
        }
    }
    let longest = {
        let head = &mut nums;
        head.push(9);
        head.len()
    };
    Ok(Output { out: format!("{rows:?} {by:?} {pair:?} {nums:?} {longest} {table:?}"), n: nums[1] })
}
