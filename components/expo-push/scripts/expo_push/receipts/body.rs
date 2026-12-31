pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let pending = cx.db.pending_tickets()?;
    if pending.is_empty() {
        return Ok(Output { delivered: 0, failed: 0 });
    }
    let ids: Vec<Json> = pending.iter().map(|t| Json::str(&t.ticket_id)).collect();
    let payload = Json::object(&[("ids", Json::array(ids))]).to_text();
    let ans = cx.http.post_json("https://exp.host/--/api/v2/push/getReceipts", &payload);
    if !ans.ok() {
        return Err(Error::ExpoFailed);
    }
    let parsed = Json::parse(&ans.body).map_err(|_| Error::ExpoFailed)?;
    let Some(data) = parsed.get("data") else {
        return Ok(Output { delivered: 0, failed: 0 });
    };

    let mut delivered = 0i64;
    let mut failed = 0i64;
    for ticket in &pending {
        let Some(rec) = data.get(&ticket.ticket_id) else {
            continue;
        };
        let st = rec.text("status").unwrap_or("");
        if st == "ok" {
            cx.db.mark_ticket(ticket.id, "delivered", "", cx.now)?;
            delivered += 1;
        } else if st == "error" {
            let err_code = rec.text("details.error").unwrap_or_else(|| rec.text("message").unwrap_or("error"));
            cx.db.mark_ticket(ticket.id, "error", err_code, cx.now)?;
            if err_code == "DeviceNotRegistered" {
                cx.db.deactivate_token(ticket.token_id, cx.now)?;
            }
            failed += 1;
        }
    }
    Ok(Output { delivered, failed })
}
