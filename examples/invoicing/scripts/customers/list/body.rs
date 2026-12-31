pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    let customers = cx.db.customers(cx.actor.id)?;
    Ok(Output { customers })
}
