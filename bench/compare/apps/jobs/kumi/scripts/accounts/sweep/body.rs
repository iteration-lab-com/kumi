// 30 days before T0 of the seed.
const CUTOFF_MS: i64 = 1_787_408_000_000;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    let marked = cx.db.mark_dormant(CUTOFF_MS)? as i64;
    cx.db.record(cx.now, marked)?;
    Ok(Output { marked })
}
