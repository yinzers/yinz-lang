use ynz_lsp::{
    capabilities::PositionEncoding, code_action::code_action_response, position::LineTable,
    state::ServerState,
};

pub struct QuickFix {
    pub action: lsp_types::CodeAction,
    pub edit: lsp_types::TextEdit,
    pub token_range: lsp_types::Range,
}

pub fn quick_fix_over_token(
    source: &str,
    file_path: &str,
    token_offset: usize,
    token_length: usize,
    title_fragment: &str,
) -> QuickFix {
    let mut state = ServerState::new(PositionEncoding::Utf8);
    let uri = lsp_types::Url::from_file_path(file_path).expect("valid path");
    state.open_document(uri.clone(), source.to_string());

    let table = LineTable::new(source);
    let token_range = lsp_types::Range {
        start: table.byte_offset_to_position(source, token_offset, PositionEncoding::Utf8),
        end: table.byte_offset_to_position(
            source,
            token_offset + token_length,
            PositionEncoding::Utf8,
        ),
    };
    let actions = code_action_response(&state, &uri, token_range);
    let action = actions
        .iter()
        .find_map(|entry| match entry {
            lsp_types::CodeActionOrCommand::CodeAction(candidate)
                if candidate.title.contains(title_fragment) =>
            {
                Some(candidate.clone())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no quick-fix mentioning {title_fragment}: {actions:#?}"));
    let edits = action
        .edit
        .as_ref()
        .and_then(|edit| edit.changes.as_ref())
        .and_then(|changes| changes.get(&uri))
        .expect("edit for the file");
    assert_eq!(edits.len(), 1);
    let edit = edits[0].clone();
    QuickFix {
        action,
        edit,
        token_range,
    }
}
