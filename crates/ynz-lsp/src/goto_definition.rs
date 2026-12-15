//! `textDocument/definition` handler — jump to the declaration site of a symbol.
//!
//! Delegates to `ynz_typeck::def_site_for_offset` which resolves the symbol at the
//! cursor position through local scope → file-level declarations → imports.
//! Cross-file jumps return a `Location` pointing to the origin file's URI.

use lsp_types::{GotoDefinitionResponse, Location};

use crate::{
    position::LineTable,
    state::{uri_for_source_file, ServerState},
};

/// Compute the go-to-definition response for a cursor position.
///
/// Returns `Some(GotoDefinitionResponse)` when the offset resolves to a known
/// declaration; `None` when the offset is on whitespace, a keyword, or an
/// unresolved identifier (LSP clients show "No definition found").
///
/// Time: O(1) salsa cache hit after the first call at this offset; O(AST) on
/// cache miss (same cost as hover).
pub fn definition_response(
    state: &ServerState,
    uri: &lsp_types::Url,
    position: lsp_types::Position,
) -> Option<GotoDefinitionResponse> {
    let text = state.text_for(uri)?;
    let table = state.line_table_for(uri)?;
    let byte_offset = table.position_to_byte_offset(text, position, state.encoding)?;
    let sf = state.source_file_for(uri)?;

    let (origin_sf, decl_span) = ynz_typeck::def_site_for_offset(&state.db, sf, byte_offset)?;

    // Convert decl_span byte offsets to LSP Positions.  The origin file may differ
    // from the active file (cross-file jump); we need the origin's line table.
    let origin_uri = uri_for_source_file(&state.db, origin_sf);
    let origin_text = origin_sf.text(&state.db);
    let origin_table = LineTable::new(&origin_text);

    let range =
        origin_table.span_to_range(&origin_text, decl_span.start, decl_span.end, state.encoding);

    let location = Location {
        uri: origin_uri,
        range,
    };
    Some(GotoDefinitionResponse::Scalar(location))
}
