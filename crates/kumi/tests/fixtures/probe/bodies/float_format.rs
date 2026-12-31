pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let x = input.b as f64 / 8.0;
    let whole = input.b as f64;
    let (w, prec) = (9, 3);
    let out = format!(
        "{x} {whole} {x:.2} {whole:.2} {x:.0} {x:8.1}| {x:<8.1}| {x:^8.1}| {x:+} {whole:+.3} {x:08.2} {x:?} {whole:?} {:.prec$} {:>w$.3} {:*^12.1}",
        x * 3.0, whole, x / 3.0
    );
    let edge = format!("{:.2} {:+} {:06} {:?} {:.1} {:.1}", f64::NAN, f64::NAN, f64::INFINITY, -0.0f64, 0.25f64, 0.35f64);
    let chosen = format!("{:.1$}|{:.*}", x, 4, whole);
    let other = format!("{:>6}|{:<6}|{:.1}|{:^7}|{:5}|", true, false, true, 'x', 'y');
    Ok(Output { out: format!("{out} {edge} {chosen} {other}"), n: (x * 100.0) as i64 })
}
