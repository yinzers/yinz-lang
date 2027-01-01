mod quick_fix_harness;

use quick_fix_harness::quick_fix_over_token;

#[test]
fn medium_a_pipe_between_types_gets_a_quick_fix_that_writes_or_over_exactly_the_pipe() {
    let src = "shape Circle { radius: Number }\nshape Square { side: Number }\nshape Figure = Circle | Square\n";
    let pipe_offset = src.find(" | ").expect("` | ` in source") + 1;
    let fix = quick_fix_over_token(src, "/tmp/ynz_union_pipe.ynz", pipe_offset, 1, "`or`");
    assert_eq!(fix.action.title, "Write `or` instead of `|`");
    assert_eq!(fix.edit.new_text, "or");
    assert_eq!(fix.edit.range, fix.token_range);
}
