pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(invitation) = cx.db.invitation(&sha256_hex(&input.token), cx.now)? else { return Err(Error::InvalidInvitation) };
    // Someone who is in the team already keeps their role; the invitation is used up either way.
    if cx.db.me(invitation.team_id, cx.actor.id)?.is_none() {
        cx.db.join(invitation.team_id, cx.actor.id, &invitation.role, cx.now)?;
    }
    cx.db.used(cx.now, invitation.id)?;
    Ok(Output { team_id: invitation.team_id })
}
