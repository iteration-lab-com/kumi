//! Shared formatting, FTS5 query sanitizer, and JSON helpers.

pub fn sanitize_fts_query(raw: &str) -> String {
    let mut terms: Vec<String> = Vec::new();
    for part in raw.split_whitespace() {
        let cleaned: String = part
            .chars()
            .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        if !cleaned.is_empty() {
            // Quote each token + prefix wildcard so hyphens like "INV-4821" work cleanly in FTS5.
            terms.push(format!("\"{cleaned}\"*"));
        }
        if terms.len() >= 8 {
            break;
        }
    }
    terms.join(" AND ")
}

pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn conflict_json(
    expected_version: i64,
    current_version: i64,
    column_id: i64,
    position: i64,
    title: &str,
    description: &str,
    priority: &str,
    assignee_id: Option<i64>,
    updated_at: i64,
) -> String {
    let assignee = match assignee_id {
        Some(id) => id.to_string(),
        None => "null".to_string(),
    };
    format!(
        "{{\"error\":\"conflict\",\"message\":\"Card was modified by another session (expected v{expected_version}, server is v{current_version}).\",\"expected_version\":{expected_version},\"current\":{{\"version\":{current_version},\"column_id\":{column_id},\"position\":{position},\"title\":{},\"description\":{},\"priority\":{},\"assignee_id\":{assignee},\"updated_at\":{updated_at}}}}}",
        json_escape(title),
        json_escape(description),
        json_escape(priority),
    )
}

pub fn priority_badge_class(priority: &str) -> &'static str {
    match priority {
        "urgent" => "bg-rose-500/15 text-rose-300 border-rose-500/30",
        "high" => "bg-amber-500/15 text-amber-300 border-amber-500/30",
        "medium" => "bg-sky-500/15 text-sky-300 border-sky-500/30",
        _ => "bg-slate-500/15 text-slate-300 border-slate-500/30",
    }
}

pub fn role_badge_class(role: &str) -> &'static str {
    match role {
        "admin" => "bg-blue-500/15 text-blue-300 border-blue-500/30",
        "member" => "bg-emerald-500/15 text-emerald-300 border-emerald-500/30",
        _ => "bg-purple-500/15 text-purple-300 border-purple-500/30",
    }
}
