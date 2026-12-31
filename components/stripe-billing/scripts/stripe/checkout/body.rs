// Where Stripe sends the browser back to: the address your app is served at.
const SITE: &str = "http://127.0.0.1:8080";
// The Stripe prices (price_...) a caller may subscribe to. The first is the one a request
// without a price gets. A price that is not listed is refused: the browser does not choose
// what is on offer.
const PRICES: &[&str] = &["price_replace_me"];

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let price = match input.price {
        Some(price) => price,
        None => PRICES.first().map(|p| p.to_string()).unwrap_or_default(),
    };
    if !PRICES.contains(&price.as_str()) {
        return Err(Error::UnknownPrice);
    }
    let user = cx.actor.id.to_string();
    let known = cx.db.customer(cx.actor.id)?;
    let (success, cancel) = (format!("{SITE}/billing?checkout=done"), format!("{SITE}/billing"));
    let mut fields: Vec<(&str, &str)> = vec![
        ("mode", "subscription"),
        ("line_items[0][price]", &price),
        ("line_items[0][quantity]", "1"),
        ("success_url", &success),
        ("cancel_url", &cancel),
        // The webhook reads these back when the checkout completes, and ties the customer to the
        // user. Two, because the first can also be set by a buyer (a Stripe Payment Link takes
        // `?client_reference_id=` in its address) and the second only by this request.
        ("client_reference_id", &user),
        ("metadata[kumi_user]", &user),
    ];
    // Someone who has paid before keeps their customer; Stripe makes one for everybody else.
    if let Some(row) = &known {
        fields.push(("customer", &row.customer));
    }
    // A caller whose answer got lost tries again, and that is a new call. The key Stripe
    // tells requests apart by is therefore made from what this checkout is about, not from
    // the call: who, which price, which customer (it changes what is sent, and Stripe
    // refuses one key for two different requests), and the caller's own attempt, or the hour
    // when it sent none. A second try is then the same request, and Stripe answers it with
    // the session it already made instead of making another.
    let attempt = input.attempt.unwrap_or_else(|| format!("hour-{}", cx.now / 3_600_000));
    let customer = known.as_ref().map_or("", |row| row.customer.as_str());
    let key = format!("checkout-{}", &sha256_hex(&format!("{user}\n{price}\n{customer}\n{attempt}"))[..40]);
    let answer = cx.http.key(&key).post_form("https://api.stripe.com/v1/checkout/sessions", &fields);
    if answer.status == 0 {
        return Err(Error::StripeUnavailable);
    }
    match answer.text("url").filter(|_| answer.ok()) {
        Some(url) => Ok(Output { url }),
        None => Err(Error::StripeRefused),
    }
}
