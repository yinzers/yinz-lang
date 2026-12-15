fn assert_formatting_keeps_source(source: &str) {
    let formatted = ynz_fmt::format(source).expect("format a bare sleep program");
    assert_eq!(formatted, source);
}

#[test]
fn high_formatting_a_bare_sleep_statement_inserts_a_wait_keyword_the_user_never_wrote() {
    assert_formatting_keeps_source("function entrypoint() -> Nothing {\n  sleep(10)\n}\n");
}

#[test]
fn high_formatting_a_written_wait_sleep_statement_drops_the_wait_keyword_the_user_wrote() {
    assert_formatting_keeps_source("function entrypoint() -> Nothing {\n  wait sleep(10)\n}\n");
}
