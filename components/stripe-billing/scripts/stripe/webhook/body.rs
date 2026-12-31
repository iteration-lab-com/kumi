pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // Stripe delivers an event more than once. The second time there is nothing left to do.
    if cx.db.seen(&input.id)?.is_some() {
        return Ok(Output { handled: false });
    }
    let kind = short(cx.payload.text("type"), 100);
    // When Stripe made the event, which is not when it arrives: events can come out of order.
    let at_ms = cx.payload.int("created").map(|s| s.saturating_mul(1000)).unwrap_or(cx.now);
    let handled = match kind.as_str() {
        "checkout.session.completed" => checkout_done(cx)?,
        "customer.subscription.created" | "customer.subscription.updated" | "customer.subscription.deleted" => subscription(cx, at_ms)?,
        // Every other event is taken and left alone. Answering with an error would make
        // Stripe send it again for days.
        _ => false,
    };
    cx.db.record(&input.id, &kind, cx.now)?;
    Ok(Output { handled })
}

/// A text from the event, without control characters and no longer than a column should hold.
fn short(text: Option<String>, most: usize) -> String {
    text.unwrap_or_default().chars().filter(|c| !c.is_control()).take(most).collect()
}

/// The checkout was started by `stripe/checkout`, which named the user: tie the customer to them.
/// "Started by `stripe/checkout`" is what `metadata.kumi_user` says: only a request made
/// with the account's secret key can set a session's metadata. `client_reference_id` alone
/// does not say it: a Payment Link of the same Stripe account lets the *buyer* write any id
/// there, and a buyer could tie their customer to someone else's user.
fn checkout_done(cx: &mut Cx) -> Result<bool, Error> {
    let named = cx.payload.text("data.object.metadata.kumi_user");
    let user = cx.payload.text("data.object.client_reference_id").filter(|id| named.as_ref() == Some(id)).and_then(|id| id.parse::<i64>().ok()).filter(|id| *id > 0);
    let customer = short(cx.payload.text("data.object.customer"), 255);
    let Some(user_id) = user else { return Ok(false) };
    if customer.is_empty() {
        return Ok(false);
    }
    // One customer per user, one user per customer: whichever is there already stays.
    if cx.db.customer_of_user(user_id)?.is_some() || cx.db.user_of_customer(&customer)?.is_some() {
        return Ok(false);
    }
    cx.db.add_customer(user_id, &customer, cx.now)?;
    Ok(true)
}

/// A subscription was made, changed or ended: keep what Stripe says about it now.
fn subscription(cx: &mut Cx, at_ms: i64) -> Result<bool, Error> {
    let id = short(cx.payload.text("data.object.id"), 255);
    let customer = short(cx.payload.text("data.object.customer"), 255);
    let status = short(cx.payload.text("data.object.status"), 40);
    if id.is_empty() || customer.is_empty() || status.is_empty() {
        return Ok(false);
    }
    let price = short(cx.payload.text("data.object.items.data.0.price.id"), 255);
    // Where the period's end is depends on the API version of the Stripe account.
    let period_end = cx
        .payload
        .int("data.object.current_period_end")
        .or_else(|| cx.payload.int("data.object.items.data.0.current_period_end"))
        .map(|s| s.saturating_mul(1000));
    match cx.db.subscription(&id)? {
        // An older event that arrives after a newer one: the newer state stands.
        Some(row) if row.updated_ms > at_ms => Ok(false),
        Some(row) => {
            cx.db.set_subscription(&status, &price, period_end, at_ms, row.id)?;
            Ok(true)
        }
        None => {
            cx.db.add_subscription(&customer, &id, &status, &price, period_end, at_ms)?;
            Ok(true)
        }
    }
}
