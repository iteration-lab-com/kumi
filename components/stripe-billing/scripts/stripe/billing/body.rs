pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // The newest subscription of the caller's customer, by the time of Stripe's last word on it.
    let subscription = cx.db.current(cx.actor.id)?;
    let active = subscription.as_ref().is_some_and(|s| s.status == "active" || s.status == "trialing");
    // Stripe sends the browser back here before its webhook has arrived: say that it is on its way.
    let just_paid = input.checkout.as_deref() == Some("done") && !active;
    Ok(Output { subscription, active, just_paid })
}
