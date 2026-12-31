// The address your app is served at: a mailed notification's link starts with it.
const SITE: &str = "http://127.0.0.1:8080";

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let link = input.link.unwrap_or_default();
    // A link is a path of this app: `/invoices/17`. Never an address someone typed.
    if !link.is_empty() && (!link.starts_with('/') || link.starts_with("//")) {
        return Err(Error::Invalid("link: must be a path of this app, such as /invoices/17".to_string()));
    }
    // --- Notifying a user. These lines, with the queries `notify` and `mail_for`, are what
    // --- a script of your own takes over (README: "Notifying from a script").
    cx.db.notify(input.user_id, &input.kind, &input.title, &link, cx.now)?;
    let mailed = match cx.db.mail_for(input.user_id, &input.kind)? {
        Some(to) => {
            cx.mail.send(&to, &input.title, &format!("{}\n\n{SITE}{}\n", input.title, if link.is_empty() { "/notifications" } else { &link }));
            true
        }
        None => false,
    };
    // --- The row and the mail are part of this call: if the call fails, neither exists.
    Ok(Output { mailed })
}
