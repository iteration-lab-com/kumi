/// What a value is, told by its variant: what each variant holds decides types further on.
fn weigh(j: &Json) -> i64 {
    match j {
        Json::Null => 0,
        Json::Bool(b) => i64::from(*b),
        Json::Int(n) => (*n).clamp(-50, 50),
        Json::Float(f) => *f as i64,
        Json::Str(s) => s.len() as i64,
        Json::Arr(items) => items.len() as i64 * 100,
        Json::Obj(fields) => fields.iter().map(|(k, _)| k.len() as i64).sum(),
    }
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let parsed = Json::parse(r#"{"a":null,"bb":[1,2.5,"x",true,null],"ccc":{"d":"e"},"n":7}"#).unwrap_or(Json::Null);
    let mut n = weigh(&parsed) + weigh(&Json::Null) + weigh(&Json::Int(input.a));
    let mut names = Vec::new();
    if let Json::Obj(fields) = &parsed {
        for (k, v) in fields {
            n += weigh(v);
            names.push(k.clone());
            if let Json::Arr(items) = v {
                let texts: Vec<_> = items.iter().filter_map(|x| x.as_str()).collect();
                names.extend(texts.iter().map(|t| t.to_uppercase()));
                n += items.iter().map(weigh).sum::<i64>();
            }
        }
    }
    let nothing = matches!(parsed, Json::Null) || !matches!(Json::Null, Json::Null);
    let first = match &parsed {
        Json::Obj(fields) => fields.first().map(|(k, _)| k.len()).unwrap_or_default(),
        _ => 99,
    };
    Ok(Output { out: format!("{} {nothing} {first}", names.join(",")), n })
}
