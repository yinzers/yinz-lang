use ynz_lsp::{
    capabilities::PositionEncoding, code_action::code_action_response, position::LineTable,
    state::ServerState,
};

#[test]
fn medium_a_pipe_between_types_gets_a_quick_fix_that_writes_or_over_exactly_the_pipe() {
    let src = "shape Circle { radius: Number }\nshape Square { side: Number }\nshape Figure = Circle | Square\n";
    let mut state = ServerState::new(PositionEncoding::Utf8);
    let uri = lsp_types::Url::from_file_path("/tmp/ynz_union_pipe.ynz").expect("valid path");
    state.open_document(uri.clone(), src.to_string());

    let offset = src.find(" | ").expect("` | ` in source") + 1;
    let table = LineTable::new(src);
    let range = lsp_types::Range {
        start: table.byte_offset_to_position(src, offset, PositionEncoding::Utf8),
        end: table.byte_offset_to_position(src, offset + 1, PositionEncoding::Utf8),
    };
    let actions = code_action_response(&state, &uri, range);
    let action = actions
        .iter()
        .find_map(|entry| match entry {
            lsp_types::CodeActionOrCommand::CodeAction(a) if a.title.contains("`or`") => Some(a),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no quick-fix for `|`: {actions:#?}"));
    assert_eq!(action.title, "Write `or` instead of `|`");
    let edits = action
        .edit
        .as_ref()
        .and_then(|edit| edit.changes.as_ref())
        .and_then(|changes| changes.get(&uri))
        .expect("edit for the file");
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].new_text, "or");
    assert_eq!(edits[0].range, range);
}
