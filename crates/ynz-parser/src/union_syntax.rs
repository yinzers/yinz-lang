use std::collections::HashMap;

use ynz_diagnostics::{Diagnostic, DiagnosticKind, SourceSpan};

use crate::parser::token_display;
use crate::token::{Spanned, Token};

pub(crate) fn starts_with_capital_letter(name: &str) -> bool {
    name.chars().next().is_some_and(char::is_uppercase)
}

pub(crate) fn names_a_listed_type(token: &Token, token_after: &Token) -> bool {
    match token {
        Token::Identifier(name) => starts_with_capital_letter(name) && *token_after != Token::Dot,
        _ => false,
    }
}

pub(crate) fn type_tokens_as_yinz_source(tokens: &[Spanned<Token>]) -> String {
    let mut source = String::new();
    let mut previous: Option<&Token> = None;
    for spanned in tokens {
        let text = match &spanned.value {
            Token::Identifier(name) => name.as_str(),
            Token::Pipe | Token::Or => "or",
            Token::SelfType => "Self",
            other => token_display(other),
        };
        let closes_or_separates = matches!(
            spanned.value,
            Token::Gt | Token::Comma | Token::RParen | Token::RBracket | Token::Lt | Token::LParen
        );
        let follows_opener = matches!(previous, Some(Token::Lt | Token::LParen | Token::LBracket));
        if previous.is_some() && !closes_or_separates && !follows_opener {
            source.push(' ');
        }
        source.push_str(text);
        previous = Some(&spanned.value);
    }
    source
}

pub(crate) fn pipe_union_error(
    pipe_span: SourceSpan,
    union_as_written_with_or: &str,
) -> Diagnostic {
    let slots = HashMap::from([("union", union_as_written_with_or)]);
    let (what, what_instead, why) =
        ynz_registry::diagnostic_template_parts("UnionWrittenWithPipe", &slots)
            .expect("registry missing diagnostic_template 'UnionWrittenWithPipe'");
    Diagnostic::error(pipe_span, what, what_instead, why)
        .with_kind(DiagnosticKind::UnionWrittenWithPipe)
}

pub(crate) fn or_in_when_arm_error(or_span: SourceSpan, listed_names: &[String]) -> Diagnostic {
    let quoted: Vec<String> = listed_names
        .iter()
        .map(|name| format!("`{name}`"))
        .collect();
    let names = match quoted.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => quoted.join(""),
    };
    let lines = listed_names
        .iter()
        .map(|name| format!("`is {name} => …`"))
        .collect::<Vec<_>>();
    let lines = match lines.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => lines.join(""),
    };
    let slots = HashMap::from([("names", names.as_str()), ("lines", lines.as_str())]);
    let (what, what_instead, why) = ynz_registry::diagnostic_template_parts("OrInWhenArm", &slots)
        .expect("registry missing diagnostic_template 'OrInWhenArm'");
    Diagnostic::error(or_span, what, what_instead, why).with_kind(DiagnosticKind::OrInWhenArm)
}
