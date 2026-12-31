pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(card) = cx.db.card_row(input.id, cx.actor.id)? else {
        return Err(Error::NotFound);
    };
    let comments = cx
        .db
        .comments(card.id)?
        .into_iter()
        .map(|r| CommentItem {
            id: r.id,
            author_name: r.author_name,
            author_color: r.author_color,
            body: r.body,
            created_at: r.created_at,
            client_sent_at: r.client_sent_at,
        })
        .collect();
    let audit = cx
        .db
        .card_audit(card.id)?
        .into_iter()
        .map(|r| types::AuditView {
            id: r.id,
            card_id: r.card_id,
            actor_name: r.actor_name,
            actor_color: r.actor_color,
            action: r.action,
            detail: r.detail,
            created_at: r.created_at,
        })
        .collect();
    Ok(Output {
        id: card.id,
        board_id: card.board_id,
        column_id: card.column_id,
        column_name: card.column_name,
        title: card.title,
        description: card.description,
        priority: card.priority,
        assignee_id: card.assignee_id,
        position: card.position,
        version: card.version,
        updated_at: card.updated_at,
        client_sent_at: card.client_sent_at,
        comments,
        audit,
    })
}
