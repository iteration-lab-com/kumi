pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    // --- Sending an event. These two lines, with the query `queue`, are what a script of
    // --- your own takes over: the event's name, its data as JSON, and whose endpoints hear it.
    let (event, data) = ("ping", format!("{{\"sent_by\":{}}}", cx.actor.id));
    let queued = cx.db.queue(event, &data, cx.now, cx.actor.id, &format!("%,{event},%"))?;
    if queued > 0 {
        cx.jobs.webhooks_out_deliver(0);
    }
    // --- The deliveries are rows of this call's transaction: if the call fails, nothing is sent.
    Ok(Output { queued: queued as i64 })
}
