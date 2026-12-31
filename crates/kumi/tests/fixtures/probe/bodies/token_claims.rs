pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let token = "eyJhbGciOiJub25lIn0.eyJzdWIiOiJ1MSIsImV4cCI6MTIzLCJvayI6dHJ1ZSwiYSI6eyJiIjpbNSw2XX19.x";
    let claims = jwt_claims_unverified(token);
    let none = jwt_claims_unverified(&input.s);
    let sub = claims.text("sub").unwrap_or_default();
    let n = claims.int("exp").unwrap_or(0) + claims.int("a.b.1").unwrap_or(0);
    Ok(Output { out: format!("{sub} {:?} {:?} {} {}", claims.flag("ok"), none.text("sub"), claims.raw(), claims.sha256()), n })
}
