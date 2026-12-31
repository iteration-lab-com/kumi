fn apply(f: impl Fn(i64) -> i64, x: i64) -> i64 {
    f(f(x))
}

fn double(x: i64) -> i64 {
    x.saturating_mul(2)
}

fn label(n: i64) -> Result<String, Error> {
    if n > 60 {
        return Err(Error::Invalid(format!("b: {n} is too many")));
    }
    Ok(format!("#{n}"))
}

fn total(cx: &mut Cx, owner: i64) -> Result<i64, Error> {
    let rows = cx.db.items(owner)?;
    Ok(rows.iter().map(|r| r.qty).sum())
}

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let a = apply(double, input.b);
    let lab = label(input.b)?;
    let owner = cx.actor.id;
    let t = total(cx, owner)?;
    let ids: Vec<Option<i64>> = vec![1, 2].into_iter().map(Some).collect();
    Ok(Output { out: format!("{a} {lab} {ids:?}"), n: t })
}
