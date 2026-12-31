pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let k = input.b.clamp(0, 8) as usize;
    let mut grid = vec![vec![0i64; 3]; 3];
    grid[k % 3][(k + 1) % 3] = input.b;
    grid[0][0] += 1;
    let (a, b, c) = (grid[0][0], grid[1].len(), &grid[2]);
    let pair = (input.s.len(), input.s.is_empty());
    let nested = ((1, 2), [3, 4]);
    let ((p, _), [_, q]) = nested;
    let v: Vec<i64> = (0..10).collect();
    let windows: Vec<i64> = v.windows(3).map(|w| w[0] + w[2]).collect();
    let chunks: Vec<usize> = v.chunks(4).map(|c| c.len()).collect();
    let tail = &v[k..];
    // Panics when `k` is 8.
    let picked = v[k + 2];
    let words = vec!["a", "b", "c"];
    let joined = words.join("-") + &words.concat();
    let has = v.contains(&input.b);
    let ends = (v.first().copied(), v.last().copied(), v.get(k + 5).copied());
    Ok(Output { out: format!("{grid:?} {a} {b} {c:?} {pair:?} {p}{q} {windows:?} {chunks:?} {tail:?} {joined} {has} {ends:?}"), n: picked })
}
