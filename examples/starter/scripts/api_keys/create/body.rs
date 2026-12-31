// The most keys one user may hold that are not revoked.
const MOST: i64 = 20;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if cx.db.live_count(cx.actor.id)? >= MOST {
        return Err(Error::TooMany);
    }
    // 32 hex characters from the call's own generator. The caller is shown the key now;
    // what is kept is its hash and the first characters, enough to tell keys apart in a list.
    let key = format!("ek_{}", cx.rng.token());
    let prefix: String = key.chars().take(7).collect();
    cx.db.insert(cx.actor.id, &input.name, &prefix, &sha256_hex(&key), cx.now)?;
    Ok(Output { key, prefix })
}
