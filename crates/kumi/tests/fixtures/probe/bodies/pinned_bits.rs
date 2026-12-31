pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let a = 1;
    let pinned: i32 = a;
    let z = a.leading_zeros();
    let c = a.count_zeros();
    let _ = (input, pinned);
    Ok(Output { out: format!("{z} {c}"), n: z as i64 })
}
