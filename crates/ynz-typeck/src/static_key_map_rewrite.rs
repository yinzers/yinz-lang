use crate::static_key_map::{PromotedStaticKeyMap, StaticKeyUse, StaticKeyUseKind};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextRewrite {
    pub start: usize,
    pub end: usize,
    pub new_text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShapeRewrite {
    pub shape_name: String,
    pub shape_declaration: String,
    pub edits: Vec<TextRewrite>,
}

pub fn shape_rewrite_of(source: &str, promoted: &PromotedStaticKeyMap) -> Option<ShapeRewrite> {
    let shape_name = free_shape_name(source, &promoted.name);
    let shape_declaration = shape_declaration_text(promoted, &shape_name);
    let mut edits = vec![TextRewrite {
        start: declaration_insert_point(source, promoted.function_start),
        end: declaration_insert_point(source, promoted.function_start),
        new_text: format!("{shape_declaration}\n\n"),
    }];
    edits.push(TextRewrite {
        start: promoted.annotation_span.start,
        end: promoted.annotation_span.end,
        new_text: shape_name.clone(),
    });
    for key in &promoted.keys {
        let written_start = key.key_span.start.checked_sub(1)?;
        let written_end = key.key_span.end + 1;
        if source.get(written_start..written_end)? != format!("`{}`", key.name) {
            return None;
        }
        edits.push(TextRewrite {
            start: written_start,
            end: written_end,
            new_text: key.name.clone(),
        });
    }
    for read in &promoted.reads {
        edits.push(TextRewrite {
            start: read.span.start,
            end: read.span.end,
            new_text: field_text(promoted, read),
        });
    }
    for write in &promoted.writes {
        edits.extend(write_edits(source, promoted, write)?);
    }
    edits.sort_by_key(|edit| (edit.start, edit.end));
    Some(ShapeRewrite {
        shape_name,
        shape_declaration,
        edits,
    })
}

pub fn apply_rewrites(source: &str, edits: &[TextRewrite]) -> String {
    let mut written = String::with_capacity(source.len());
    let mut copied_to = 0;
    for edit in edits {
        written.push_str(&source[copied_to..edit.start]);
        written.push_str(&edit.new_text);
        copied_to = edit.end;
    }
    written.push_str(&source[copied_to..]);
    written
}

pub fn rewritten_region(source: &str, edits: &[TextRewrite], start: usize, end: usize) -> String {
    let inside: Vec<TextRewrite> = edits
        .iter()
        .filter(|edit| edit.start >= start && edit.end <= end && edit.start < edit.end)
        .map(|edit| TextRewrite {
            start: edit.start - start,
            end: edit.end - start,
            new_text: edit.new_text.clone(),
        })
        .collect();
    apply_rewrites(&source[start..end], &inside)
}

fn field_text(promoted: &PromotedStaticKeyMap, used: &StaticKeyUse) -> String {
    format!("{}.{}", promoted.name, promoted.keys[used.key_index].name)
}

fn write_edits(
    source: &str,
    promoted: &PromotedStaticKeyMap,
    write: &StaticKeyUse,
) -> Option<Vec<TextRewrite>> {
    match &write.kind {
        StaticKeyUseKind::OrRead => None,
        StaticKeyUseKind::IndexWrite {
            receiver_span,
            index_span,
        } => {
            let closing = source.get(index_span.end..)?.find(']')? + index_span.end + 1;
            Some(vec![TextRewrite {
                start: receiver_span.start,
                end: closing,
                new_text: field_text(promoted, write),
            }])
        }
        StaticKeyUseKind::SetWrite { value_span } => Some(vec![
            TextRewrite {
                start: write.span.start,
                end: value_span.start,
                new_text: format!("{} = ", field_text(promoted, write)),
            },
            TextRewrite {
                start: value_span.end,
                end: write.span.end,
                new_text: String::new(),
            },
        ]),
    }
}

fn shape_declaration_text(promoted: &PromotedStaticKeyMap, shape_name: &str) -> String {
    let field_lines: String = promoted
        .keys
        .iter()
        .map(|key| format!("  {}: {}\n", key.name, promoted.value.type_name()))
        .collect();
    format!("shape {shape_name} {{\n{field_lines}}}")
}

fn declaration_insert_point(source: &str, function_start: usize) -> usize {
    let mut insert_at = source[..function_start]
        .rfind('\n')
        .map_or(0, |newline| newline + 1);
    while insert_at > 0 {
        let previous_line_start = source[..insert_at - 1]
            .rfind('\n')
            .map_or(0, |newline| newline + 1);
        if !source[previous_line_start..insert_at]
            .trim()
            .starts_with("///")
        {
            break;
        }
        insert_at = previous_line_start;
    }
    insert_at
}

fn free_shape_name(source: &str, binding_name: &str) -> String {
    let base = pascal_case(binding_name);
    let mut candidate = base.clone();
    let mut suffix = 2;
    while mentions_word(source, &candidate) {
        candidate = format!("{base}{suffix}");
        suffix += 1;
    }
    candidate
}

fn pascal_case(binding_name: &str) -> String {
    binding_name
        .split('_')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut characters = part.chars();
            characters
                .next()
                .map(|first| first.to_ascii_uppercase().to_string() + characters.as_str())
                .unwrap_or_default()
        })
        .collect()
}

fn mentions_word(source: &str, word: &str) -> bool {
    source.match_indices(word).any(|(start, _)| {
        let before = source[..start].chars().next_back();
        let after = source[start + word.len()..].chars().next();
        let is_word_character = |character: char| character.is_alphanumeric() || character == '_';
        !before.is_some_and(is_word_character) && !after.is_some_and(is_word_character)
    })
}
