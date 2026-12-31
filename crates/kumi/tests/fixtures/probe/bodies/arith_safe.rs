pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let (a, b) = (input.a, input.b);
    let s = a.saturating_add(b).saturating_mul(2).saturating_sub(7);
    let c = a.checked_mul(b).unwrap_or(-1);
    let d = a.checked_div(b).map(|x| x / 2 + 1).unwrap_or(0);
    let w = a.wrapping_add(b).wrapping_mul(31);
    let e = a.rem_euclid(b.max(1)) + a.div_euclid(b.max(1)).signum();
    let m = a.min(b).max(-1000).clamp(-10, 10);
    let p = b.clamp(0, 9).pow(3);
    let u = a.abs_diff(b);
    let v = (u % 1000) as i64;
    let x = a.unsigned_abs() % 7;
    let out = format!("{s} {c} {d} {w} {e} {m} {p} {u} {x}");
    Ok(Output { out, n: v + m })
}
