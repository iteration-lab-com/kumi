pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    let kind = short(cx.payload.text("type"), 100);
    let at_ms = cx.payload.int("timestamp").unwrap_or(cx.now);
    let event_id = match cx.payload.text("id").filter(|s| !s.is_empty()) {
        Some(id) => short(Some(id), 255),
        None => cx.payload.sha256().to_string(),
    };
    if cx.db.seen(&event_id)?.is_some() {
        return Ok(Output { handled: false });
    }
    let handled = match kind.as_str() {
        "user.created" | "user.updated" => sync_user(cx, at_ms)?,
        "user.deleted" => sync_user_deleted(cx)?,
        "organizationMembership.created" => sync_membership_created(cx, at_ms)?,
        "organizationMembership.deleted" => sync_membership_deleted(cx)?,
        _ => false,
    };
    cx.db.record(&event_id, &kind, cx.now)?;
    Ok(Output { handled })
}

fn short(text: Option<String>, most: usize) -> String {
    text.unwrap_or_default().chars().filter(|c| !c.is_control()).take(most).collect()
}

fn pick_email(cx: &Cx) -> String {
    let primary_id = short(cx.payload.text("data.primary_email_address_id"), 255);
    let mut primary_verified: Option<String> = None;
    let mut first_verified: Option<String> = None;
    let mut primary_any: Option<String> = None;
    let mut first_any: Option<String> = None;
    for i in 0..16 {
        let Some(raw) = cx.payload.text(&format!("data.email_addresses.{i}.email_address")) else {
            break;
        };
        let addr = short(Some(raw), 255).to_lowercase();
        if addr.is_empty() {
            continue;
        }
        let id = short(cx.payload.text(&format!("data.email_addresses.{i}.id")), 255);
        let is_primary = !primary_id.is_empty() && id == primary_id;
        let verified = cx.payload.text(&format!("data.email_addresses.{i}.verification.status")).as_deref() == Some("verified");
        if is_primary && verified && primary_verified.is_none() {
            primary_verified = Some(addr.clone());
        }
        if verified && first_verified.is_none() {
            first_verified = Some(addr.clone());
        }
        if is_primary && primary_any.is_none() {
            primary_any = Some(addr.clone());
        }
        if first_any.is_none() {
            first_any = Some(addr);
        }
    }
    primary_verified.or(first_verified).or(primary_any).or(first_any).unwrap_or_else(String::new)
}

fn sync_user(cx: &mut Cx, at_ms: i64) -> Result<bool, Error> {
    let clerk_id = short(cx.payload.text("data.id"), 255);
    if clerk_id.is_empty() {
        return Ok(false);
    }
    let email = pick_email(cx);
    match cx.db.user_by_clerk_id(&clerk_id)? {
        Some(row) if row.updated_ms > at_ms => Ok(false),
        Some(row) => {
            cx.db.update_user(&email, at_ms, row.id)?;
            Ok(true)
        }
        None => {
            cx.db.add_user(&clerk_id, &email, "user", at_ms)?;
            Ok(true)
        }
    }
}

fn sync_user_deleted(cx: &mut Cx) -> Result<bool, Error> {
    let clerk_id = short(cx.payload.text("data.id"), 255);
    if clerk_id.is_empty() {
        return Ok(false);
    }
    let Some(row) = cx.db.user_by_clerk_id(&clerk_id)? else {
        return Ok(false);
    };
    cx.db.delete_user_memberships(&clerk_id)?;
    cx.db.delete_user(row.id)?;
    cx.session.end_all(row.id);
    Ok(true)
}

fn sync_membership_created(cx: &mut Cx, at_ms: i64) -> Result<bool, Error> {
    let org_id = short(cx.payload.text("data.organization.id"), 255);
    let user_id = short(cx.payload.text("data.public_user_data.user_id"), 255);
    if org_id.is_empty() || user_id.is_empty() {
        return Ok(false);
    }
    let org_name = short(cx.payload.text("data.organization.name"), 255);
    let org_role = {
        let r = short(cx.payload.text("data.role"), 64);
        if r.is_empty() { "org:member".to_string() } else { r }
    };
    let email = short(cx.payload.text("data.public_user_data.identifier"), 255).to_lowercase();
    if cx.db.user_by_clerk_id(&user_id)?.is_none() {
        cx.db.add_user(&user_id, &email, "user", at_ms)?;
    }
    match cx.db.org_by_clerk_id(&org_id)? {
        Some(row) => {
            if !org_name.is_empty() {
                cx.db.update_org(&org_name, at_ms, row.id)?;
            }
        }
        None => {
            cx.db.add_org(&org_id, &org_name, at_ms)?;
        }
    }
    match cx.db.membership(&org_id, &user_id)? {
        Some(row) => {
            cx.db.update_membership(&org_role, at_ms, row.id)?;
        }
        None => {
            cx.db.add_membership(&org_id, &user_id, &org_role, at_ms)?;
        }
    }
    Ok(true)
}

fn sync_membership_deleted(cx: &mut Cx) -> Result<bool, Error> {
    let org_id = short(cx.payload.text("data.organization.id"), 255);
    let user_id = short(cx.payload.text("data.public_user_data.user_id"), 255);
    if org_id.is_empty() || user_id.is_empty() {
        return Ok(false);
    }
    let removed = cx.db.delete_membership(&org_id, &user_id)?;
    Ok(removed > 0)
}
