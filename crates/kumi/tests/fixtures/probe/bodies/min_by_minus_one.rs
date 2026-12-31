pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    // The smallest number divided by -1 does not fit its type: every form of it overflows.
    // `input.a` is any i64, the smallest included; `d` is -1 for some inputs.
    let d = if input.b % 2 == 0 { -1i64 } else { 7i64 };
    let checked = (input.a.checked_rem(d), input.a.checked_div(d), input.a.checked_mul(d), input.a.checked_sub(1));
    let small = (input.b as i8).checked_rem(-1);
    let tiny = i8::MIN.checked_rem(d as i8);
    let out = format!("{:?} {:?} {:?}", checked, small, tiny);
    let n = match input.b % 4 {
        0 => input.a.rem_euclid(d),
        2 => input.a.div_euclid(d),
        1 => input.a % d,
        _ => input.a / d,
    };
    Ok(Output { out, n })
}
