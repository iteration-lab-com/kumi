// Configure via environment variables (no hardcoded keys):
// - CLERK_ISSUER: your Clerk Frontend API URL (the `iss` claim in Clerk session tokens)
// - CLERK_JWKS_JSON: the public JWKS JSON from `<CLERK_ISSUER>/.well-known/jwks.json`
// - CLERK_AUDIENCE (optional): expected `aud` claim if your JWT template sets one
// - CLERK_AZP (optional): comma-separated allowed `azp` origins (e.g. `https://app.example.com`)
const CLOCK_LEEWAY_SECS: i64 = 5;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(issuer) = cx.env.get("CLERK_ISSUER").filter(|s| !s.trim().is_empty()) else {
        return Err(Error::Unauthorized);
    };
    let Some(jwks) = cx.env.get("CLERK_JWKS_JSON").filter(|s| !s.trim().is_empty()) else {
        return Err(Error::Unauthorized);
    };
    let audience = cx.env.get("CLERK_AUDIENCE").filter(|s| !s.trim().is_empty());
    let Ok(claims) = verify_rs256_jwt_with_leeway(&input.token, &jwks, &issuer, audience.as_deref(), cx.now, CLOCK_LEEWAY_SECS) else {
        return Err(Error::Unauthorized);
    };
    if let Some(allowed) = cx.env.get("CLERK_AZP").filter(|s| !s.trim().is_empty()) {
        let matched = claims
            .azp
            .as_deref()
            .is_some_and(|azp| allowed.split(',').map(str::trim).any(|a| !a.is_empty() && a == azp));
        if !matched {
            return Err(Error::Unauthorized);
        }
    }
    if matches!(claims.sts.as_deref(), Some("pending") | Some("revoked") | Some("ended") | Some("expired") | Some("removed")) {
        return Err(Error::Unauthorized);
    }
    let clerk_id = claims.sub;
    let email = claims.email.unwrap_or_default().to_lowercase();
    let (user_id, base_role) = match cx.db.user_by_clerk_id(&clerk_id)? {
        Some(row) => {
            if !email.is_empty() {
                cx.db.update_user(&email, cx.now, row.id)?;
            }
            (row.id, row.role)
        }
        None => {
            let id = cx.db.add_user(&clerk_id, &email, "user", cx.now)?;
            (id, "user".to_string())
        }
    };
    if let Some(org_id) = &claims.org_id {
        if cx.db.org_by_clerk_id(org_id)?.is_none() {
            cx.db.add_org(org_id, "", cx.now)?;
        }
        let org_role = claims.org_role.as_deref().unwrap_or("org:member");
        match cx.db.membership(org_id, &clerk_id)? {
            Some(row) => {
                cx.db.update_membership(org_role, cx.now, row.id)?;
            }
            None => {
                cx.db.add_membership(org_id, &clerk_id, org_role, cx.now)?;
            }
        }
    }
    let session_role = match claims.org_role.as_deref() {
        Some("org:admin") => "admin",
        _ => base_role.as_str(),
    };
    cx.session.sign_in(user_id, session_role);
    Ok(Output { user_id, clerk_id, org_id: claims.org_id, org_role: claims.org_role })
}
