// How many recovery codes a user gets.
const CODES: usize = 8;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(secret) = cx.db.pending(cx.actor.id)? else { return Err(Error::NothingBegun) };
    // The code of this thirty-second step, or of the one before or after: clocks differ.
    let mut step = None;
    for at in [cx.now, cx.now - 30_000, cx.now + 30_000] {
        if totp(&secret, at) == input.code {
            step = Some(at / 30_000);
            break;
        }
    }
    let Some(step) = step else { return Err(Error::WrongCode) };
    // The step is remembered: the code that turned it on does not also sign someone in.
    cx.db.turn_on(cx.now, step, cx.actor.id)?;
    // Recovery codes: 64 bits each from the system, shown in this answer and nowhere else.
    cx.db.forget_codes(cx.actor.id)?;
    let mut codes = Vec::new();
    for _ in 0..CODES {
        let code = cx.rng.token()[..16].to_string();
        cx.db.keep_code(cx.actor.id, &sha256_hex(&code))?;
        codes.push(format!("{}-{}-{}-{}", &code[..4], &code[4..8], &code[8..12], &code[12..]));
    }
    Ok(Output { codes })
}
