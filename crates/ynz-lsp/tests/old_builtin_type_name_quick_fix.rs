// WHY: the teaching error for an old lowercase built-in type (`int`) carries a quick-fix that
// rewrites it to the PascalCase name. A missing or wrong fix leaves the user retyping every
// type by hand after the rename. This file is separate from code_action.rs because its source
// holds the old spelling `int` on purpose, so the PascalCase codemod never rewrites it
// (FILES_NEVER_REWRITTEN in ynz-pascalcase-codemod).

mod quick_fix_harness;

use quick_fix_harness::quick_fix_over_token;

// bug: the old lowercase type `int` gets no quick-fix, or a fix that writes anything but `Int` over exactly the `int` token | tier: Medium
#[test]
fn old_lowercase_type_spelling_gets_a_quick_fix_to_pascal_case() {
    let src = "function entrypoint() -> Nothing {\n  let count: int = 1\n  print(count)\n}\n";
    let offset = src.find(": int").expect("`: int` in source") + 2;
    let fix = quick_fix_over_token(src, "/tmp/ynz_old_builtin_type.ynz", offset, 3, "`Int`");
    assert_eq!(fix.action.title, "Write `Int` instead of `int`");
    assert_eq!(
        fix.action.kind.as_ref(),
        Some(&lsp_types::CodeActionKind::QUICKFIX)
    );
    assert_eq!(fix.edit.new_text, "Int");
    assert_eq!(fix.edit.range, fix.token_range);
}
