pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // Only whoever reads the mailbox has the code; what is compared is its hash.
    if cx.db.confirm(cx.now, cx.actor.id, &input.kind, &sha256_hex(&input.code))? == 0 {
        return Err(Error::WrongCode);
    }
    Ok(Output { confirmed: true })
}
