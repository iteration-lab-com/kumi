pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // The type was decided by the file's bytes before this ran (`accept` in the spec): what
    // is only called a picture never gets here. An SVG is not among the types: it is a
    // document that can carry script, and a picture of a user is shown to other users.
    let before = cx.db.mine(cx.actor.id)?;
    let picture = cx.files.keep(&input.picture)?;
    match before {
        Some(old) => {
            cx.db.replace(picture, cx.now, cx.actor.id)?;
            // The picture before is let go with this call; its bytes go once nothing names them.
            if old != picture {
                cx.files.forget(old);
            }
        }
        None => {
            cx.db.first(cx.actor.id, picture, cx.now)?;
        }
    }
    Ok(Output { picture })
}
