// The most endpoints one user may have.
const MOST: i64 = 10;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // A public https address: a name with a dot in it and a letter, no user name, no port tricks,
    // and no dot at its end (`localhost.` is this machine to a resolver and another text to a rule).
    // This is the early, friendly refusal. The one that counts is the server's, when it sends: it
    // resolves the name once, refuses an address that is this machine or a private network, and
    // connects to the address it checked.
    let host = input.url.strip_prefix("https://").map(|rest| rest.split(['/', '?', '#']).next().unwrap_or("").to_lowercase());
    let inside = [".local", ".internal", ".localhost", ".lan", ".home.arpa", ".svc", ".corp", ".home", ".intranet", ".private", ".localdomain", ".test"];
    let public = host.is_some_and(|h| {
        h.contains('.')
            && !h.ends_with('.')
            && h.chars().any(|c| c.is_ascii_alphabetic())
            && h.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
            && !inside.iter().any(|end| h.ends_with(end))
    });
    if !public || input.url.contains(char::is_whitespace) {
        return Err(Error::Invalid("url: must be a public https address, such as https://example.com/hooks/in".to_string()));
    }
    // The kinds it wants: words separated by commas, or all of them.
    let events: String = match input.events.as_deref() {
        None | Some("*") => "*".to_string(),
        Some(list) => list.split(',').map(|e| e.trim()).filter(|e| !e.is_empty()).collect::<Vec<_>>().join(","),
    };
    if events != "*" && !events.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-' | ',')) {
        return Err(Error::Invalid("events: names such as invoice.paid, separated by commas, or * for all".to_string()));
    }
    if cx.db.count(cx.actor.id)? >= MOST {
        return Err(Error::TooMany);
    }
    // The secret every delivery to this endpoint is signed with. Its owner reads it on their page.
    let secret = format!("whsec_{}", cx.rng.token());
    cx.db.add(cx.actor.id, &input.url, &secret, &events, cx.now)?;
    Ok(Output { secret })
}
