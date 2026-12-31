pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let v: Vec<i64> = vec![input.b, 3, -2, 8, 0, 5];
    let mut seen: Vec<i64> = Vec::new();
    let pairs: Vec<(usize, i64)> = v.iter().copied().enumerate().filter(|(i, x)| { seen.push(*x); i % 2 == 0 || *x > 4 }).collect();
    let zipped: Vec<i64> = v.iter().zip(v.iter().skip(1)).map(|(a, b)| a - b).collect();
    let chained: Vec<i64> = v.iter().take(2).chain(v.iter().rev().take(2)).copied().collect();
    let flat: Vec<i64> = v.windows(2).flat_map(|w| vec![w[0], w[1]]).filter(|x| *x != 0).collect();
    let chunks: Vec<i64> = v.chunks(4).map(|c| c.iter().sum::<i64>()).collect();
    let pos = v.iter().position(|x| *x == 8);
    let firstbig = v.iter().find(|x| **x > 4).copied();
    let all = v.iter().all(|x| *x > -3);
    let folded = v.iter().fold(String::new(), |mut acc, x| { acc.push_str(&x.to_string()); acc });
    let lastmax = v.iter().max_by_key(|x| (**x).abs() % 4).copied();
    let firstmin = v.iter().min_by_key(|x| (**x).abs() % 4).copied();
    let stepped: Vec<i64> = (0..input.b.clamp(0, 20)).step_by(3).collect();
    let skipped: Vec<i64> = v.iter().copied().skip_while(|x| *x > 0).take_while(|x| *x != 0).collect();
    Ok(Output { out: format!("{:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {all} {folded} {:?} {:?} {:?} {:?}", seen, pairs, zipped, chained, flat, chunks, pos, firstbig, lastmax, firstmin, stepped, skipped), n: v.len() as i64 })
}
