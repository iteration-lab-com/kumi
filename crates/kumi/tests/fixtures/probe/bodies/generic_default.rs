fn pairs<K: Ord + Clone, V: Default>(keys: &[K]) -> BTreeMap<K, V> {
    keys.iter().map(|k| (k.clone(), V::default())).collect()
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let counts = pairs::<_, i64>(&[2u8, 1]);
    Ok(Output { out: format!("{counts:?}"), n: input.b })
}
