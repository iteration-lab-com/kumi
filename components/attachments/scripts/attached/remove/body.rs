pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(file) = cx.db.mine(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    cx.db.remove(input.id, cx.actor.id)?;
    // The kept file is let go with this call's commit; its bytes go once no row names them.
    cx.files.forget(file);
    Ok(Output { removed: true })
}
