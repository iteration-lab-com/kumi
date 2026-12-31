pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(hdr) = cx.db.board_header(input.id, cx.actor.id)? else {
        return Err(Error::NotFound);
    };
    let page = input.page.unwrap_or(1);
    let per_col: i64 = 25;
    let offset = (page - 1).saturating_mul(per_col);
    let q_raw = input.q.as_deref().unwrap_or("").trim().to_string();
    let fts = helpers::util::sanitize_fts_query(&q_raw);
    let priority = input.priority.as_deref().filter(|s| !s.is_empty());
    let sort = input.sort.as_deref().unwrap_or("position");
    let has_filters = !q_raw.is_empty() || priority.is_some() || input.assignee_id.is_some() || sort != "position" || page > 1;

    let raw_cols = cx.db.board_columns(hdr.board_id)?;
    let total_cards = cx.db.total_board_cards(hdr.board_id)?;
    let mut matched_cards: i64 = 0;
    let mut columns: Vec<types::ColumnView> = Vec::with_capacity(raw_cols.len());

    for col in raw_cols {
        let (col_total, rows) = if !fts.is_empty() {
            let cnt = cx.db.col_count_fts(&fts, hdr.board_id, col.id, priority, input.assignee_id)?;
            let r = cx.db.col_cards_fts(&fts, hdr.board_id, col.id, priority, input.assignee_id, per_col, offset)?;
            (cnt, r)
        } else {
            let cnt = cx.db.col_count_plain(hdr.board_id, col.id, priority, input.assignee_id)?;
            let r = if sort == "updated_desc" {
                cx.db.col_cards_updated(hdr.board_id, col.id, priority, input.assignee_id, per_col, offset)?
            } else {
                cx.db.col_cards_pos(hdr.board_id, col.id, priority, input.assignee_id, per_col, offset)?
            };
            (cnt, r)
        };
        matched_cards += col_total;
        let cards: Vec<types::CardView> = rows
            .into_iter()
            .map(|r| types::CardView {
                id: r.id,
                column_id: r.column_id,
                column_name: r.column_name,
                title: r.title,
                description: r.description,
                priority_class: helpers::util::priority_badge_class(&r.priority).to_string(),
                priority: r.priority,
                assignee_id: r.assignee_id,
                assignee_name: r.assignee_name,
                assignee_color: r.assignee_color,
                position: r.position,
                version: r.version,
                updated_at: r.updated_at,
                client_sent_at: r.client_sent_at,
            })
            .collect();
        let shown_count = cards.len() as i64;
        let over_wip = col.wip_limit > 0 && col_total > col.wip_limit;
        columns.push(types::ColumnView {
            id: col.id,
            slug: col.slug,
            name: col.name,
            position: col.position,
            wip_limit: col.wip_limit,
            total_count: col_total,
            shown_count,
            over_wip,
            cards,
        });
    }

    let members: Vec<types::MemberView> = cx
        .db
        .team_members(hdr.team_id)?
        .into_iter()
        .map(|m| types::MemberView {
            user_id: m.user_id,
            name: m.name,
            email: m.email,
            role: m.role,
            avatar_color: m.avatar_color,
        })
        .collect();

    let cutoff = cx.now.saturating_sub(35_000);
    let presence: Vec<types::PresenceView> = cx
        .db
        .active_presence(hdr.board_id, cutoff)?
        .into_iter()
        .map(|p| types::PresenceView {
            session_key: p.session_key,
            user_id: p.user_id,
            user_name: p.user_name,
            avatar_color: p.avatar_color,
            active_card_id: p.active_card_id,
            last_seen_at: p.last_seen_at,
        })
        .collect();
    let presence_count = presence.len() as i64;

    let audit: Vec<types::AuditView> = cx
        .db
        .recent_audit(hdr.board_id)?
        .into_iter()
        .map(|a| types::AuditView {
            id: a.id,
            card_id: a.card_id,
            actor_name: a.actor_name,
            actor_color: a.actor_color,
            action: a.action,
            detail: a.detail,
            created_at: a.created_at,
        })
        .collect();

    let jobs: Vec<types::JobView> = cx
        .db
        .recent_jobs(hdr.board_id)?
        .into_iter()
        .map(|j| types::JobView {
            id: j.id,
            card_id: j.card_id,
            event_type: j.event_type,
            status: j.status,
            attempts: j.attempts,
            processed_at: j.processed_at,
        })
        .collect();

    let (latest_card_id, latest_card_version, latest_sent_at) = match cx.db.latest_mutation(hdr.board_id)? {
        Some(m) => (m.id, m.version, m.client_sent_at),
        None => (0, 0, 0),
    };

    let can_write = hdr.viewer_role != "viewer";
    let can_delete = hdr.viewer_role == "admin";
    let viewer_role_class = helpers::util::role_badge_class(&hdr.viewer_role).to_string();
    let has_prev = page > 1;
    let prev_page = if page > 1 { page - 1 } else { 1 };
    let has_next = columns.iter().any(|c| c.total_count > offset + per_col);
    let next_page = page + 1;

    Ok(Output {
        board_id: hdr.board_id,
        board_name: hdr.board_name,
        team_name: hdr.team_name,
        viewer_id: cx.actor.id,
        viewer_name: hdr.viewer_name,
        viewer_email: hdr.viewer_email,
        viewer_color: hdr.viewer_color,
        viewer_role: hdr.viewer_role,
        viewer_role_class,
        can_write,
        can_delete,
        q: q_raw,
        priority: priority.unwrap_or("").to_string(),
        assignee_id: input.assignee_id,
        sort: sort.to_string(),
        page,
        has_prev,
        prev_page,
        has_next,
        next_page,
        has_filters,
        total_cards,
        matched_cards,
        latest_sent_at,
        latest_card_id,
        latest_card_version,
        server_now: cx.now,
        columns,
        members,
        presence,
        presence_count,
        audit,
        jobs,
    })
}
