pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // The invoice is looked up before the file is kept: a file for an invoice that is not
    // the caller's is never stored.
    let Some(invoice) = cx.db.invoice(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    let file = cx.files.keep(&input.doc)?;
    let attachment = cx.db.insert(invoice.id, file, &input.doc.name, input.doc.size, cx.now)?;
    Ok(Output { id: invoice.id, attachment, file_name: input.doc.name.clone() })
}
