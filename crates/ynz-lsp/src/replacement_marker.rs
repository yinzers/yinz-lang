//! The Replacement-category surface for the three auto-promotion hints
//! (`array_to_fixed_promotion`, `let_to_const_promotion`,
//! `map_to_shape_promotion`).
//!
//! The compiler already chose the stricter form (`fixed`, `const`); the editor
//! shows that choice on the token the user wrote, not as extra text:
//!
//! - a `promotable` semantic-token modifier marks the `array` / `let` token
//!   (`semantic_tokens`),
//! - hovering the marked token teaches the decision (`hover::promotion_hover`),
//! - a `refactor.rewrite` code action writes the stricter form into the source
//!   (`code_action`).
//!
//! The marks come from the typeck promotion passes — the same analysis the
//! compiler promotes from — and are never re-derived here.

use lsp_types::{Position, Range, TextEdit};
use ynz_parser::{SourceFile, SourceFileRegistry};
use ynz_typeck::{
    array_to_fixed_promotion_hints, let_to_const_promotion_hints, map_to_shape_promotion_hints,
    static_key_map_rewrite::TextRewrite, PromotionKind,
};

use crate::{
    capabilities::PositionEncoding,
    position::{contains_inclusive, LineTable},
};

/// What the code action writes into the source for a promoted token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PromotionRewrite {
    /// Replace the marked token with one keyword (`Fixed`, `const`).
    Keyword(&'static str),
    /// Apply every edit, in source order (`Map` → a declared `shape`).
    Edits(Vec<TextRewrite>),
}

/// One token the compiler promoted: the written `Array`, `let` or `Map` plus
/// the rewrite that writes the stricter form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromotionMark {
    /// Registry `[[muted_hint_domain]]` name; selects the hover text.
    pub domain: &'static str,
    /// Byte offset of the first byte of the marked token.
    pub start: usize,
    /// Byte offset one past the last byte of the marked token.
    pub end: usize,
    pub rewrite: PromotionRewrite,
    /// Code-action title.
    pub action_title: &'static str,
}

const ARRAY_TO_FIXED_DOMAIN: &str = "array_to_fixed_promotion";
const LET_TO_CONST_DOMAIN: &str = "let_to_const_promotion";
const MAP_TO_SHAPE_DOMAIN: &str = "map_to_shape_promotion";

/// Every promoted `array` / `let` token in `sf`, in no particular order.
///
/// Time: O(P) over the typeck promotion hints (salsa-cached passes).
/// Space: O(P).
pub fn promotion_marks(db: &dyn SourceFileRegistry, sf: SourceFile) -> Vec<PromotionMark> {
    let array_hints = array_to_fixed_promotion_hints(db, sf);
    let let_hints = let_to_const_promotion_hints(db, sf);
    let map_hints = map_to_shape_promotion_hints(db, sf);
    array_hints
        .iter()
        .chain(let_hints.iter())
        .chain(map_hints.iter())
        .filter_map(|hint| {
            let span = hint.keyword_span.as_ref()?;
            let (domain, rewrite, action_title) = match hint.kind {
                PromotionKind::ArrayToFixed => (
                    ARRAY_TO_FIXED_DOMAIN,
                    PromotionRewrite::Keyword("Fixed"),
                    "Write 'Fixed' instead of 'Array'",
                ),
                PromotionKind::LetToConst => (
                    LET_TO_CONST_DOMAIN,
                    PromotionRewrite::Keyword("const"),
                    "Write 'const' instead of 'let'",
                ),
                PromotionKind::MapToShape => (
                    MAP_TO_SHAPE_DOMAIN,
                    PromotionRewrite::Edits(hint.rewrite_edits.clone()),
                    "Write a shape instead of a Map",
                ),
            };
            Some(PromotionMark {
                domain,
                start: span.start,
                end: span.end,
                rewrite,
                action_title,
            })
        })
        .collect()
}

/// The mark whose token the cursor is on. A cursor at the token's end byte only
/// counts when no other token starts there (whitespace or end of file follows),
/// matching `hover::token_at_offset`, which resolves such an offset to the
/// following token: hovering the `<` of `array<int>` must not show the `array`
/// hover.
///
/// Time: O(M).  Space: O(1).
pub fn mark_at_offset<'marks>(
    marks: &'marks [PromotionMark],
    text: &str,
    byte_offset: usize,
) -> Option<&'marks PromotionMark> {
    marks.iter().find(|mark| {
        if !contains_inclusive(&(mark.start..mark.end), byte_offset) {
            return false;
        }
        byte_offset < mark.end
            || text
                .get(mark.end..)
                .and_then(|after_token| after_token.chars().next())
                .is_none_or(char::is_whitespace)
    })
}

/// Build the `TextEdit`s that write the stricter form: for a keyword
/// promotion one edit covering exactly the marked token (never the `<int>`
/// type arguments or the initializer); for `Map` → `shape` every edit of the
/// rewrite, in source order.
///
/// Time: O(E) given the line table.  Space: O(E).
pub fn promotion_edits(
    text: &str,
    mark: &PromotionMark,
    table: &LineTable,
    encoding: PositionEncoding,
) -> Vec<TextEdit> {
    let position_of = |byte: usize| -> Position {
        table.byte_offset_to_position(text, byte.min(text.len()), encoding)
    };
    let edit_of = |start: usize, end: usize, new_text: &str| TextEdit {
        range: Range {
            start: position_of(start),
            end: position_of(end),
        },
        new_text: new_text.to_string(),
    };
    match &mark.rewrite {
        PromotionRewrite::Keyword(keyword) => vec![edit_of(mark.start, mark.end, keyword)],
        PromotionRewrite::Edits(rewrites) => rewrites
            .iter()
            .map(|rewrite| edit_of(rewrite.start, rewrite.end, &rewrite.new_text))
            .collect(),
    }
}
