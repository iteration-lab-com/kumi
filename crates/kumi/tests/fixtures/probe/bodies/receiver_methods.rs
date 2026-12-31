struct Amount {
    value: i64,
}

struct Summary {
    other: Amount,
}

impl Amount {
    fn to_json(&self) -> Json {
        Json::from(self.value)
    }
}

impl Summary {
    fn to_json(&self) -> Json {
        self.other.to_json()
    }
}

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let run = Summary { other: Amount { value: input.a } };
    Ok(Output { out: run.to_json().to_text(), n: input.b })
}
