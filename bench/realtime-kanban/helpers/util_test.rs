#[test]
fn sanitizes_fts_queries_safely() {
    assert_eq!(helpers::util::sanitize_fts_query("INV-4821 VAT"), "\"INV-4821\"* AND \"VAT\"*");
    assert_eq!(helpers::util::sanitize_fts_query("   \"quoted\" (bad)  "), "\"quoted\"* AND \"bad\"*");
    assert_eq!(helpers::util::sanitize_fts_query("!!!"), "");
}

#[test]
fn formats_409_conflict_json() {
    let body = helpers::util::conflict_json(1, 2, 3, 0, "Title \"A\"", "Desc", "urgent", Some(1), 999);
    assert!(body.contains("\"error\":\"conflict\""));
    assert!(body.contains("\"version\":2"));
    assert!(body.contains("Title \\\"A\\\""));
}
