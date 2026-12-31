pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    // `abs_diff` of two `i32` is a `u32`: its square overflows where a `u64` would not.
    let a = input.b as i32;
    let far = a.abs_diff(-100_000);
    let near = a.abs_diff(3);
    let small = (input.b as i8).unsigned_abs();
    let squared = if input.b > 60 { far * far } else { near * near };
    Ok(Output { out: format!("{far} {near} {small} {}", small.wrapping_add(200)), n: squared as i64 })
}
