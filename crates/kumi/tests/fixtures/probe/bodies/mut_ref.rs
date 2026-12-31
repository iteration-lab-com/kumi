fn bump(v: &mut Vec<i64>, n: i64) {
    v.push(n);
}

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let mut list = vec![1i64];
    // The helper changes the caller's vector through a reference.
    bump(&mut list, input.b);
    let n = list.len() as i64;
    Ok(Output { out: format!("{list:?}"), n })
}
