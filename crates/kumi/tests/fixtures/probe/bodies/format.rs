pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let (a, b) = (input.a % 100000, input.b);
    let name = input.s.as_str();
    let t = input.t.as_deref().unwrap_or("-");
    let out = format!(
        "[{a:>8}] [{a:<8}] [{a:^9}] [{b:05}] [{b:+}] [{name:?}] [{name:>6}] [{name:.3}] [{:x}] [{:#X}] [{:08b}] [{0}-{0}] [{t}] [{{}}] [{:?}] [{:?}]",
        b & 255,
        b & 255,
        b & 15,
        input.t,
        (a, name)
    );
    Ok(Output { out, n: a })
}
