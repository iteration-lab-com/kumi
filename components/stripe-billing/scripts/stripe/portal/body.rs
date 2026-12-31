// Where Stripe sends the browser back to: the address your app is served at.
const SITE: &str = "http://127.0.0.1:8080";

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    let Some(row) = cx.db.customer(cx.actor.id)? else { return Err(Error::NoCustomer) };
    let back = format!("{SITE}/billing");
    let answer = cx.http.post_form("https://api.stripe.com/v1/billing_portal/sessions", &[("customer", &row.customer), ("return_url", &back)]);
    if answer.status == 0 {
        return Err(Error::StripeUnavailable);
    }
    match answer.text("url").filter(|_| answer.ok()) {
        Some(url) => Ok(Output { url }),
        None => Err(Error::StripeRefused),
    }
}
