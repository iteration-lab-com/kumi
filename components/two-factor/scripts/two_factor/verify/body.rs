pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(sign_in) = cx.db.open(&sha256_hex(&input.challenge), cx.now)? else { return Err(Error::NoSuchSignIn) };
    let Some(second) = cx.db.second_step(sign_in.user_id)? else { return Err(Error::NoSuchSignIn) };
    // As people type it: without spaces and hyphens, in lower case.
    let code: String = input.code.chars().filter(|c| !c.is_whitespace() && *c != '-').collect::<String>().to_lowercase();
    let mut right = false;
    if code.len() == 6 && code.chars().all(|c| c.is_ascii_digit()) {
        // The code of this thirty-second step, or of the one before or after (clocks
        // differ), and only for a step later than the last one a code was taken for.
        for at in [cx.now, cx.now - 30_000, cx.now + 30_000] {
            if at / 30_000 > second.last_step && totp(&second.secret, at) == code {
                right = cx.db.take_step(at / 30_000, sign_in.user_id)? == 1;
                break;
            }
        }
    } else {
        right = cx.db.take_recovery(cx.now, sign_in.user_id, &sha256_hex(&code))? == 1;
    }
    if !right {
        // Counted, and kept: this answer is not an error, because an error would undo the
        // count with everything else the call wrote. Five, and the sign-in is over.
        cx.db.wrong(sign_in.id)?;
        return Ok(Output { signed_in: false, challenge: input.challenge });
    }
    cx.db.done(cx.now, sign_in.id)?;
    cx.session.sign_in(sign_in.user_id, &sign_in.role);
    Ok(Output { signed_in: true, challenge: String::new() })
}
