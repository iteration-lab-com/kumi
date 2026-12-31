pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let parts: Vec<f64> = input.s.split(' ').map(|p| p.len() as f64 / 10.0).collect();
    let sum: f64 = parts.iter().sum();
    let none: f64 = parts.iter().filter(|p| **p > 1000.0).sum();
    let product: f64 = parts.iter().map(|p| p + 1.0).product();
    let mean = sum / parts.len() as f64;
    let top = parts.iter().cloned().fold(0.0, f64::max);
    Ok(Output { out: format!("{sum} {none} {none:?} {product:.4} {mean:.3} {top:.1}"), n: parts.len() as i64 })
}
