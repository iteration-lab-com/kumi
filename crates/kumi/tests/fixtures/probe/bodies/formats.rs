pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let w = (input.b.rem_euclid(9) + 1) as usize;
    let name = input.s.clone();
    let a = format!("{0}-{0}-{1}", input.b, name);
    let b = format!("{name:>w$}|{name:<w$}|{name:^w$}|{:>1$}", input.b, w);
    let c = format!("{:08.3}|{:+05}|{:#x}|{:#b}|{:#o}|{:x}|{:X}", name, input.b, input.b, input.b.rem_euclid(16), input.b.rem_euclid(64), input.a, input.a);
    let d = format!("{:?}|{:?}|{:?}|{:?}", name, name.chars().next(), (input.b, name.as_str()), Some(&name));
    let e = format!("{{}}{{{}}}", input.b);
    let f = format!("{:5}|{:<5}|{:^5}|{:>5}|{:05}", input.b, input.b, input.b, true, input.b % 100);
    let g = format!("{:.2}|{:.0}|{:10.4}|{:-^9}", name, name, name, "ab");
    Ok(Output { out: format!("{a} {b} {c} {d} {e} {f} {g}"), n: 0 })
}
