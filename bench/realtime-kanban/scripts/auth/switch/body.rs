pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if cx.db.count_teams()? == 0 {
        let _t = cx.db.seed_teams(cx.now)?;
        let _u = cx.db.seed_users(cx.now)?;
        let _m = cx.db.seed_members()?;
        let _b = cx.db.seed_boards(cx.now)?;
        let _c = cx.db.seed_columns()?;
        let _cards = cx.db.seed_cards(cx.now)?;
        let _cm = cx.db.seed_comments(cx.now)?;
        let _a = cx.db.seed_audit(cx.now)?;
    }
    let email = input.email.trim().to_ascii_lowercase();
    let Some(user) = cx.db.find_user(&email)? else {
        return Err(Error::NotFound);
    };
    cx.session.sign_in(user.id, &user.role);
    Ok(Output {
        user_id: user.id,
        board_id: user.board_id,
        role: user.role,
    })
}
