pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(mine) = cx.db.mine(cx.actor.id)? else { return Ok(Output { on: false }) };
    // As people type it: without spaces and hyphens, in lower case.
    let code: String = input.code.chars().filter(|c| !c.is_whitespace() && *c != '-').collect::<String>().to_lowercase();
    let from_app = [cx.now, cx.now - 30_000, cx.now + 30_000].iter().any(|at| at / 30_000 > mine.last_step && totp(&mine.secret, *at) == code);
    if !from_app && cx.db.recovery(cx.actor.id, &sha256_hex(&code))?.is_none() {
        return Err(Error::WrongCode);
    }
    cx.db.off(cx.actor.id)?;
    cx.db.forget_codes(cx.actor.id)?;
    cx.db.forget_challenges(cx.actor.id)?;
    Ok(Output { on: false })
}
