pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let roll = cx.rng.range(1, 6);
    let token = cx.rng.token();
    let again = cx.rng.range(input.b, input.b + 10);
    let when = date(cx.now) + " " + &datetime(cx.now + input.b * 86_400_000);
    let price = money(input.a % 1_000_000_007);
    let early = date(input.a / 1000);
    Ok(Output { out: format!("{roll} {token} {again} {when} {price} {early}"), n: roll + again })
}
