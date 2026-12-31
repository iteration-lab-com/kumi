pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if cx.db.board_access(input.id, cx.actor.id)?.is_none() {
        return Err(Error::NotFound);
    }
    let page = input.page.unwrap_or(1);
    let limit = input.limit.unwrap_or(25);
    let offset = (page - 1).saturating_mul(limit);
    let priority = input.priority.as_deref().filter(|s| !s.is_empty());
    let sort = input.sort.as_deref().unwrap_or("updated_desc");
    let fts = input
        .q
        .as_deref()
        .map(helpers::util::sanitize_fts_query)
        .filter(|s| !s.is_empty());

    let (total, rows) = if let Some(ref fts_q) = fts {
        let t = cx.db.count_fts(fts_q, input.id, priority, input.assignee_id, input.column_id)?;
        let r = if sort == "position" {
            cx.db.search_fts_pos(fts_q, input.id, priority, input.assignee_id, input.column_id, limit, offset)?
        } else {
            cx.db.search_fts_updated(fts_q, input.id, priority, input.assignee_id, input.column_id, limit, offset)?
        };
        (t, r)
    } else {
        let t = cx.db.count_filtered(input.id, priority, input.assignee_id, input.column_id)?;
        let r = if sort == "position" {
            cx.db.list_pos(input.id, priority, input.assignee_id, input.column_id, limit, offset)?
        } else {
            cx.db.list_updated(input.id, priority, input.assignee_id, input.column_id, limit, offset)?
        };
        (t, r)
    };

    let cards = rows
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

    Ok(Output {
        total,
        page,
        limit,
        cards,
    })
}
