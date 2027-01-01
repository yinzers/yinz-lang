use std::collections::BTreeSet;

use ynz_diagnostics::DiagnosticKind;
use ynz_parser::find_type_positions;
use ynz_pascalcase_codemod::yinz_source::{
    note_unexpected_parse_problems, ParseDiagnostics, Rename, SourceRewriter, Unparseable,
    YinzRewrite,
};

const WORD_THAT_JOINS_UNION_VARIANTS: &str = "or";

pub struct UnionPipes;

impl SourceRewriter for UnionPipes {
    fn mentions_candidate(&self, text: &str) -> bool {
        text.contains('|')
    }

    fn rewrite(
        &self,
        file_label: &str,
        source: &str,
        on_diagnostics: ParseDiagnostics,
    ) -> Result<YinzRewrite, Unparseable> {
        let found = find_type_positions(file_label, source);
        let mut result = YinzRewrite::default();
        note_unexpected_parse_problems(
            source,
            &found.diagnostics,
            |diagnostic| matches!(diagnostic.kind, Some(DiagnosticKind::UnionWrittenWithPipe)),
            on_diagnostics,
            &mut result,
        )?;

        let mut seen_starts = BTreeSet::new();
        for span in &found.positions.union_pipes {
            if source.get(span.start..span.end) != Some("|") {
                return Err(Unparseable {
                    reason: format!("span {}..{} is not a `|`", span.start, span.end),
                });
            }
            if seen_starts.insert(span.start) {
                result.renames.push(Rename {
                    start: span.start,
                    end: span.end,
                    new_name: WORD_THAT_JOINS_UNION_VARIANTS,
                });
            }
        }
        result.renames.sort_by_key(|rename| rename.start);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ynz_pascalcase_codemod::yinz_source::apply_renames;

    fn rewritten(source: &str) -> String {
        let rewrite = UnionPipes
            .rewrite("t.ynz", source, ParseDiagnostics::Reject)
            .expect("test source parses");
        apply_renames(source, &rewrite.renames)
    }

    #[test]
    fn high_bit_or_between_numbers_or_a_pipe_in_a_string_is_rewritten_into_or() {
        let source = "\
shape Circle { radius: Int }
shape Square { side: Int }
shape Shape = Circle | Square
function pick(flags: Int, figure: Circle | Square | Nothing) -> Int {
  const mask = flags | 4
  const label = `a | b`
  if (figure is Circle | Square) {
    return mask
  }
  return 0
}
";
        let expected = "\
shape Circle { radius: Int }
shape Square { side: Int }
shape Shape = Circle or Square
function pick(flags: Int, figure: Circle or Square or Nothing) -> Int {
  const mask = flags | 4
  const label = `a | b`
  if (figure is Circle or Square) {
    return mask
  }
  return 0
}
";
        assert_eq!(rewritten(source), expected);
    }

    #[test]
    fn high_a_second_run_changes_nothing() {
        let once = rewritten("shape Shape = Circle | Square\n");
        assert_eq!(once, "shape Shape = Circle or Square\n");
        let rewrite = UnionPipes
            .rewrite("t.ynz", &once, ParseDiagnostics::Reject)
            .expect("rewritten source parses");
        assert!(rewrite.renames.is_empty());
    }
}
