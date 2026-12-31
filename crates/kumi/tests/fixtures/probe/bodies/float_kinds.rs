pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let x = input.b as f64 / 7.0;
    let inside = (0.0..=1.0).contains(&x);
    let below = (0.0..1.0).contains(&1.0) || (..x).contains(&x);
    let edge = (-0.7..=x).contains(&x);
    let part = (x * 0.1).sin() + (x * 0.2).cos() + (x.abs() + 1.0).ln();
    let turned = x.to_radians().to_degrees() + x.atan2(2.0) + x.hypot(3.0);
    let left = x.rem_euclid(2.0) + (x.abs() + 1.0).recip() + (x.abs() + 1.0).log10() + (x / 100.0).exp();
    Ok(Output { out: format!("{inside} {below} {edge} {part} {turned} {left:.3}"), n: left as i64 })
}
