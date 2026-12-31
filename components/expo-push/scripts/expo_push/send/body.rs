pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let tokens = cx.db.active_tokens(input.user_id)?;
    if tokens.is_empty() {
        return Ok(Output { sent: 0, deactivated: 0 });
    }
    let extra_data = input.data.as_deref().and_then(|raw| Json::parse(raw).ok());
    let mut tickets: Vec<(i64, String)> = Vec::new();
    let mut dead: Vec<i64> = Vec::new();

    for chunk in tokens.chunks(100) {
        let mut msgs = Vec::with_capacity(chunk.len());
        for row in chunk {
            let mut pairs = vec![
                ("to", Json::str(&row.token)),
                ("title", Json::str(&input.title)),
                ("body", Json::str(&input.body)),
            ];
            if let Some(ref d) = extra_data {
                pairs.push(("data", d.clone()));
            }
            msgs.push(Json::object(&pairs));
        }
        let body = Json::array(msgs).to_text();
        let ans = cx.http.post_json("https://exp.host/--/api/v2/push/send", &body);
        if !ans.ok() {
            return Err(Error::ExpoFailed);
        }
        let parsed = Json::parse(&ans.body).map_err(|_| Error::ExpoFailed)?;
        let entries = parsed.get("data").map(Json::items).unwrap_or(&[]);
        for (row, entry) in chunk.iter().zip(entries.iter()) {
            let status = entry.text("status").unwrap_or("");
            if status == "ok" {
                if let Some(id) = entry.text("id").filter(|s| !s.is_empty()) {
                    tickets.push((row.id, id.to_string()));
                }
            } else if entry.text("details.error") == Some("DeviceNotRegistered") {
                dead.push(row.id);
            }
        }
    }

    for (token_id, ticket_id) in &tickets {
        cx.db.record_ticket(*token_id, ticket_id, cx.now)?;
    }
    for token_id in &dead {
        cx.db.deactivate_token(*token_id, cx.now)?;
    }
    Ok(Output { sent: tickets.len() as i64, deactivated: dead.len() as i64 })
}
