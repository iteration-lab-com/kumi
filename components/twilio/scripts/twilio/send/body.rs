pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let account_sid = cx.env.get("TWILIO_ACCOUNT_SID").unwrap_or("").trim().to_string();
    let default_from = cx.env.get("TWILIO_FROM").unwrap_or("").trim().to_string();
    let from = input.from.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&default_from);
    if account_sid.is_empty() || from.is_empty() {
        return Err(Error::MissingConfig);
    }

    let url = format!("https://api.twilio.com/2010-04-01/Accounts/{}/Messages.json", url_encode(&account_sid));
    let mut fields: Vec<(&str, &str)> = vec![
        ("To", input.to.trim()),
        ("From", from),
        ("Body", &input.body),
    ];
    if let Some(cb) = input.status_callback.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        fields.push(("StatusCallback", cb));
    }

    let ans = cx.http.post_form(&url, &fields);
    if !ans.ok() {
        return Err(Error::TwilioFailed);
    }
    let parsed = Json::parse(&ans.body).map_err(|_| Error::TwilioFailed)?;
    let sid = parsed.text("sid").filter(|s| !s.is_empty()).ok_or(Error::TwilioFailed)?.to_string();
    let status = parsed.text("status").unwrap_or("queued").to_string();
    cx.db.record_message(&sid, input.to.trim(), from, &input.body, &status, cx.now)?;
    Ok(Output { sid, status })
}
