fn half(n: i64) -> Option<i64> {
    if n % 2 == 0 { Some(n / 2) } else { None }
}

fn quarter(n: i64) -> Option<i64> {
    let h = half(n)?;
    half(h)
}

fn checked(n: i64) -> Result<i64, String> {
    if n < 0 { Err(format!("negative {n}")) } else { Ok(n) }
}

fn both(a: i64, b: i64) -> Result<i64, String> {
    let x = checked(a)?;
    let y = checked(b)?;
    Ok(x.min(1000) + y)
}

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let b = input.b;
    let t = input.t.as_deref();
    let q = quarter(b).map(|x| x + 1).filter(|x| *x > 2).or(Some(-1));
    let len = t.map(str::len).unwrap_or(0);
    let r = both(input.a, b).map_err(|e| e.to_uppercase());
    let msg = match &r {
        Ok(v) => format!("ok {v}"),
        Err(e) => e.clone(),
    };
    let z = t.zip(half(b)).map(|(s, h)| format!("{s}{h}")).unwrap_or_else(|| "none".to_string());
    let e = checked(b).ok().and_then(half).ok_or("odd");
    let chain = t.filter(|s| !s.is_empty()).map_or(0, |s| s.len() as i64);
    let flat = Some(half(b)).flatten().is_some();
    let xor = half(b).xor(t.map(|_| 0)).is_some();
    Ok(Output { out: format!("{q:?} {len} {msg} {z} {e:?} {flat} {xor}"), n: r.unwrap_or(-7) + chain })
}
