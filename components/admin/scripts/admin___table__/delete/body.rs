pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // __each_ref__
    if cx.db.used_by___ref_table_____ref_column__(input.id)? > 0 {
        return Err(Error::Invalid("id: rows of __ref_table__ still point at this row (__ref_column__); delete or move them first".to_string()));
    }
    // __end__
    if cx.db.remove(input.id)? == 0 {
        return Err(Error::NotFound);
    }
    Ok(Output { id: input.id })
}
