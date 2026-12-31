// How long a failed delivery waits before each next try, in minutes. After the last, it is given up.
const WAITS: [i64; 5] = [1, 5, 30, 120, 720];

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    let Some(d) = cx.db.due(cx.now)? else { return Ok(Output { sent: false }) };
    // What is sent: the delivery's id (a receiver that sees an id twice has seen that
    // delivery already), the event, when it happened, and the data as the script gave it.
    let body = format!("{{\"id\":{},\"event\":{},\"created\":{},\"data\":{}}}", d.id, json_text(&d.event), d.created_ms / 1000, d.payload);
    // Signed over the time and the body, so that neither can be changed and an old delivery
    // cannot be sent again later: HMAC-SHA-256 of "<seconds>.<body>" under the endpoint's secret.
    let at = (cx.now / 1000).to_string();
    let signature = format!("sha256={}", hmac_sha256_hex(&d.secret, &format!("{at}.{body}")));
    let answer = cx.http.header("x-webhook-timestamp", &at).header("x-webhook-signature", &signature).post_json(&d.url, &body);
    // Everything below writes: the request above came first.
    let tried = d.attempts as usize;
    if answer.ok() {
        cx.db.delivered(answer.status, cx.now, d.id)?;
    } else if let Some(minutes) = WAITS.get(tried) {
        // No answer, or one that says no: wait, longer each time, and come back when it is due.
        cx.db.again(answer.status, cx.now, cx.now + minutes * 60_000, d.id)?;
        cx.jobs.webhooks_out_deliver(minutes * 60_000);
    } else {
        cx.db.failed(answer.status, cx.now, d.id)?;
    }
    // One delivery a run: the next one that is due gets a run of its own.
    if cx.db.more(cx.now)? > 0 {
        cx.jobs.webhooks_out_deliver(0);
    }
    Ok(Output { sent: answer.ok() })
}
