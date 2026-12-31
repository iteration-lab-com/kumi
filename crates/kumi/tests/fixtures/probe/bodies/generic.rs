fn first<T: Clone>(v: &[T]) -> Option<T> {
    v.first().cloned()
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    Ok(Output { out: String::new(), n: first(&[input.b]).unwrap_or(0) })
}
