/// Hand-written recursive-descent parser for M2 (Pratt precedence climber for expressions).
///
/// Error recovery strategy:
///   - In statement position: on an unexpected token, emit a diagnostic, consume the
///     offending token, and return `Some(Stmt::Expr(Expr::Error(...)))` so the block
///     parser keeps going.
///   - In expression atom position: if the unexpected token is `}`, `let`, `const`,
///     `function`, or EOF, do NOT consume it — return `Expr::Error` and let the
///     enclosing statement parser see the boundary. Otherwise consume and return Error.
///   - In the Pratt loop: on a missing RHS after a binary operator, the atom parser
///     returns `Expr::Error` without consuming the boundary token. The result is a
///     `BinOp` with an Error RHS, which the type-checker gates on (skips the body).
///   - `parse_stmt` always returns `Some(_)`, never `None`. `None` is reserved for
///     `parse_function_decl` which has no meaningful partial result.
///
/// Every AST node carries a SourceSpan so downstream stages can point
/// diagnostics at exact source locations.
use ynz_ast::nodes::{
    BinOpKind, Block, CallExpr, ConstDecl, ContractSig, Expr, FieldDecl, ForDestructureBinding,
    FunctionDecl, GenericParam, ImportDecl, ImportItem, ImportKind, Item, MatchArm, MatchPattern,
    MatchPatternKind, Module, OptionsDecl, OwnershipModifier, Param, PostfixOpKind, ReExport,
    ReExportItem, ReceiverKind, ShapeDecl, Stmt, StructLitField, Type, TypePath, UnaryOpKind,
};
// TypePath is also used for Expr::Is
use ynz_diagnostics::builtin_type_names::{
    old_builtin_type_name_diagnostic, pascal_case_name_for_old_builtin_type,
};
use ynz_diagnostics::{Diagnostic, DiagnosticBucket, SourceSpan};

use crate::out_of_precision_literal::out_of_precision_literal_error;
use crate::token::{Spanned, Token};
use crate::type_positions::{ConstantReadReceiver, TypePositions};
use crate::union_syntax::{
    names_a_listed_type, or_in_when_arm_error, pipe_union_error, type_tokens_as_yinz_source,
};

pub struct Parser<'a> {
    file: &'a str,
    tokens: &'a [Spanned<Token>],
    pos: usize,
    pub diags: DiagnosticBucket,
    expr_depth: u32,
    /// Mirrors `expr_depth` for statement/block recursion (`parse_block` <-> `parse_stmt`
    /// via `if`/`while`/`for` bodies). Unguarded, this recursion overflows the stack on
    /// deeply nested source with a raw abort (no diagnostic, bypasses the driver's ICE
    /// hook entirely).
    block_depth: u32,
    /// Whether the `StatementNestingTooDeep` diagnostic has already been emitted this
    /// parse — a typed flag instead of a brittle
    /// `d.what.starts_with("Nesting too deep")` string match (which silently stops
    /// deduping the moment the registry template's WHAT text changes a single word).
    nesting_too_deep_reported: bool,
    /// When `true`, the current token is logically `>` — the first half of a `>>` token
    /// that was split while closing a nested generic type. `peek()` returns `&Token::Gt`
    /// and `advance()` consumes it by clearing this flag (without incrementing `pos`).
    /// The actual `>>` token at `pos` will then be seen on the next call to `peek()`.
    pending_gt: bool,
    /// Where type names were read, for source-rewriting tools. `None` (the compiler's setting)
    /// records nothing; see [`Parser::record_type_positions`].
    type_positions: Option<TypePositions>,
}

impl<'a> Parser<'a> {
    pub fn new(file: &'a str, tokens: &'a [Spanned<Token>]) -> Self {
        Self {
            file,
            tokens,
            pos: 0,
            diags: DiagnosticBucket::new(),
            expr_depth: 0,
            block_depth: 0,
            nesting_too_deep_reported: false,
            pending_gt: false,
            type_positions: None,
        }
    }

    /// Turn on recording of the source spans read as types (see
    /// [`crate::type_positions::TypePositions`]). Off by default; the compiler never calls it.
    pub fn record_type_positions(&mut self) {
        self.type_positions = Some(TypePositions::default());
    }

    /// The recorded type positions, or `None` when recording was never turned on.
    pub fn take_type_positions(&mut self) -> Option<TypePositions> {
        self.type_positions.take()
    }

    fn record_union_pipe(&mut self, span: &SourceSpan) {
        if let Some(positions) = &mut self.type_positions {
            positions.union_pipes.push(span.clone());
        }
    }

    fn advance_past_union_joiner(&mut self, first_pipe: &mut Option<SourceSpan>) {
        if matches!(self.peek(), Token::Pipe) {
            let pipe_span = self.current_span();
            self.record_union_pipe(&pipe_span);
            first_pipe.get_or_insert(pipe_span);
        }
        self.advance();
    }

    fn record_type_name(&mut self, span: &SourceSpan) {
        if let Some(positions) = &mut self.type_positions {
            positions.type_names.push(span.clone());
        }
    }

    fn peek(&self) -> &Token {
        if self.pending_gt {
            return &Token::Gt;
        }
        self.tokens
            .get(self.pos)
            .map(|s| &s.value)
            .unwrap_or(&Token::Eof)
    }

    fn peek_ahead(&self, offset: usize) -> &Token {
        self.tokens
            .get(self.pos + offset)
            .map(|s| &s.value)
            .unwrap_or(&Token::Eof)
    }

    fn current_span(&self) -> SourceSpan {
        self.tokens
            .get(self.pos)
            .map(|s| s.span.clone())
            .unwrap_or_else(|| self.eof_span())
    }

    fn eof_span(&self) -> SourceSpan {
        let last = self.tokens.last();
        let offset = last.map(|s| s.span.end).unwrap_or(0);
        SourceSpan::new(self.file, offset, offset)
    }

    fn advance(&mut self) -> &Spanned<Token> {
        if self.pending_gt {
            // Consume the synthetic Gt without moving pos — the underlying `>>` token stays.
            self.pending_gt = false;
            return &self.tokens[self.pos];
        }
        let tok = &self.tokens[self.pos];
        if !tok.value.is_eof() {
            self.pos += 1;
        }
        tok
    }

    fn expect(&mut self, expected: &Token) -> Option<SourceSpan> {
        if self.peek() == expected {
            let span = self.current_span();
            self.advance();
            Some(span)
        } else {
            None
        }
    }

    /// True when the current token is a statement-boundary sentinel.
    /// The atom parser uses this to avoid consuming delimiters that belong
    /// to the enclosing block or function.
    fn is_stmt_boundary(&self) -> bool {
        matches!(
            self.peek(),
            Token::RBrace
                | Token::Eof
                | Token::Let
                | Token::Const
                | Token::Function
                | Token::Shape
                | Token::Base
                | Token::Options
                | Token::If
                | Token::When
                | Token::While
                | Token::For
                | Token::Return
        )
    }

    /// Scan forward past all tokens until `}` or EOF to recover after a parse error.
    fn recover_to_rbrace(&mut self) {
        loop {
            match self.peek() {
                Token::RBrace | Token::Eof => break,
                _ => {
                    self.advance();
                }
            }
        }
    }

    pub fn parse_module(&mut self) -> Module {
        let start = self.current_span();
        let mut items = Vec::new();
        // Doc-comment accumulator: lines collected since the last non-doc token.
        // Cleared when an item consumes it or when a break_after=true discards the chain.
        let mut doc_buffer: Vec<String> = Vec::new();

        while !matches!(self.peek(), Token::Eof) {
            match self.peek().clone() {
                Token::DocComment {
                    content,
                    break_after,
                } => {
                    self.advance();
                    if break_after {
                        // Blank line between this doc and the next content — discard chain.
                        doc_buffer.clear();
                    } else {
                        doc_buffer.push(content);
                    }
                    continue;
                }
                Token::Import => {
                    doc_buffer.clear(); // imports don't carry doc comments in M8
                    if let Some(decl) = self.parse_import_decl() {
                        items.push(Item::ImportDecl(decl));
                    }
                }
                Token::Export => {
                    let doc = Self::take_doc(&mut doc_buffer);
                    self.parse_export_item_with_doc(&mut items, doc);
                }
                Token::Function => {
                    let doc = Self::take_doc(&mut doc_buffer);
                    if let Some(mut decl) = self.parse_function_decl() {
                        decl.doc = doc;
                        items.push(Item::Function(decl));
                    }
                }
                Token::Shape => {
                    let doc = Self::take_doc(&mut doc_buffer);
                    if let Some(mut decl) = self.parse_shape_decl(false) {
                        decl.doc = doc;
                        items.push(Item::ShapeDecl(decl));
                    }
                }
                Token::Options => {
                    let doc = Self::take_doc(&mut doc_buffer);
                    if let Some(mut decl) = self.parse_options_decl() {
                        decl.doc = doc;
                        items.push(Item::OptionsDecl(decl));
                    }
                }
                Token::Base => {
                    let doc = Self::take_doc(&mut doc_buffer);
                    let base_span = self.current_span();
                    self.advance(); // consume `base`
                    if !matches!(self.peek(), Token::Shape) {
                        self.diags.push(Diagnostic::error(
                            self.current_span(),
                            "Expected `shape` after `base`.",
                            "Write `base shape Name { ... }` to declare a shape that cannot be instantiated directly.",
                            "`base` is a modifier on `shape` — it must be immediately followed by the `shape` keyword.",
                        ));
                        let _ = (base_span, doc);
                        self.advance();
                    } else if let Some(mut decl) = self.parse_shape_decl(true) {
                        decl.doc = doc;
                        items.push(Item::ShapeDecl(decl));
                    }
                }
                _ => {
                    doc_buffer.clear(); // unrecognized token — discard pending doc
                    let span = self.current_span();
                    self.diags.push(Diagnostic::error(
                        span.clone(),
                        format!(
                            "Unexpected `{}` at the top level.",
                            token_display(self.peek())
                        ),
                        "Top-level code must be inside a `function`, `shape`, `import`, or `export` declaration.",
                        "Yinz programs are made of functions and shapes. Only declarations are allowed at the top level.",
                    ));
                    self.advance();
                }
            }
        }

        let end = self.current_span();
        Module {
            items,
            span: SourceSpan::new(self.file, start.start, end.end),
        }
    }

    /// Drain the doc_buffer into a doc string (or None if empty).
    fn take_doc(doc_buffer: &mut Vec<String>) -> Option<String> {
        if doc_buffer.is_empty() {
            None
        } else {
            let doc = doc_buffer.join("\n");
            doc_buffer.clear();
            Some(doc)
        }
    }

    /// Parse `export function/shape/options/const/base/{ ... }` with a doc comment.
    fn parse_export_item_with_doc(&mut self, items: &mut Vec<Item>, doc: Option<String>) {
        let export_start = self.current_span();
        self.advance(); // consume `export`

        match self.peek().clone() {
            Token::Function => {
                if let Some(mut decl) = self.parse_function_decl() {
                    decl.is_exported = true;
                    decl.doc = doc;
                    items.push(Item::Function(decl));
                }
            }
            Token::Shape => {
                if let Some(mut decl) = self.parse_shape_decl(false) {
                    decl.is_exported = true;
                    decl.doc = doc;
                    items.push(Item::ShapeDecl(decl));
                }
            }
            Token::Options => {
                if let Some(mut decl) = self.parse_options_decl() {
                    decl.is_exported = true;
                    decl.doc = doc;
                    items.push(Item::OptionsDecl(decl));
                }
            }
            Token::Base => {
                self.advance(); // consume `base`
                if !matches!(self.peek(), Token::Shape) {
                    self.diags.push(Diagnostic::error(
                        self.current_span(),
                        "Expected `shape` after `export base`.",
                        "Write `export base shape Name { ... }`.",
                        "`base` must be immediately followed by the `shape` keyword.",
                    ));
                    self.advance();
                } else if let Some(mut decl) = self.parse_shape_decl(true) {
                    decl.is_exported = true;
                    decl.doc = doc;
                    items.push(Item::ShapeDecl(decl));
                }
            }
            Token::Const => {
                if let Some(mut decl) = self.parse_const_decl() {
                    decl.is_exported = true;
                    decl.doc = doc;
                    items.push(Item::ConstDecl(decl));
                }
            }
            Token::LBrace => {
                if let Some(re) = self.parse_reexport(export_start.start) {
                    items.push(Item::ReExport(re));
                }
            }
            Token::Identifier(kw) if kw == "default" => {
                let span = self.current_span();
                self.advance();
                self.diags.push(Diagnostic::error(
                    span,
                    "Yinz does not have default exports.",
                    "Name the export instead: `export function foo()` or `export const PI = 3.14`.",
                    "Yinz uses named exports only — every exported item is referred to by its name in `import { name }` statements.",
                ));
            }
            _ => {
                self.diags.push(Diagnostic::error(
                    self.current_span(),
                    format!("Expected a declaration after `export`, not `{}`.", token_display(self.peek())),
                    "Write `export function foo()`, `export shape Foo { ... }`, or `` export { name } from `path` ``.",
                    "`export` makes a declaration visible to other modules.",
                ));
                self.advance();
                let _ = export_start;
            }
        }
    }

    /// Parse `import { name1, name2 as alias } from "path"` or `import ns from "path"`.
    fn parse_import_decl(&mut self) -> Option<ImportDecl> {
        let start = self.current_span().start;
        self.advance(); // consume `import`

        // Banned form: `import * as X from "..."` or `import *`
        if matches!(self.peek(), Token::Star) {
            let span = self.current_span();
            self.advance();
            // Try to consume the rest for error recovery
            while !matches!(self.peek(), Token::Eof | Token::Function | Token::Shape) {
                self.advance();
            }
            self.diags.push(Diagnostic::error(
                span,
                "Wildcard imports are not allowed in Yinz.",
                "Use a namespace import instead: `` import utils from `utils` ``.",
                "Wildcard imports make it unclear where names come from. Namespace imports (`` import ns from `path` ``) give the same access with a clear prefix.",
            ));
            return None;
        }

        // Named import: `import { name1, name2 as alias } from "..."`
        if matches!(self.peek(), Token::LBrace) {
            return self.parse_named_import(start);
        }

        // Namespace import: `import ns from "..."` or `import ns as alias from "..."`
        let (local_name, local_name_span) = match self.peek().clone() {
            Token::Identifier(n) => {
                let span = self.current_span();
                self.advance();
                (n, span)
            }
            _ => {
                self.diags.push(Diagnostic::error(
                    self.current_span(),
                    "Expected a name or `{` after `import`.",
                    "Write `` import utils from `utils` `` or `` import { fetchUser } from `services/users` ``.",
                    "`import` brings names from another module into scope.",
                ));
                return None;
            }
        };

        // Check for banned `import "path"` (side-effect import — must bind)
        if matches!(self.peek(), Token::BacktickString(_)) {
            let span = self.current_span();
            self.diags.push(Diagnostic::error(
                span,
                "Import statements must bind a name.",
                "Write `` import utils from `utils` `` to bind the module as a namespace.",
                "Yinz does not support side-effect-only imports. Every import must name what it brings into scope.",
            ));
            self.advance();
            return None;
        }

        // `as alias` (optional)
        let final_local_name = if matches!(self.peek(), Token::Identifier(n) if n == "as") {
            self.advance(); // consume `as`
            match self.peek().clone() {
                Token::Identifier(alias) => {
                    let alias_span = self.current_span();
                    self.advance();
                    ImportItem {
                        exported_name: local_name.clone(),
                        exported_name_span: local_name_span.clone(),
                        local_name: alias,
                        local_name_span: alias_span,
                    }
                }
                _ => {
                    self.diags.push(Diagnostic::error(
                        self.current_span(),
                        "Expected a name after `as` to bind the import to.",
                        "Write `` import ns as myName from `path` ``.",
                        "`as` gives the import a different local name in this file.",
                    ));
                    return None;
                }
            }
        } else {
            // No alias — namespace name is the local name
            ImportItem {
                exported_name: local_name.clone(),
                exported_name_span: local_name_span.clone(),
                local_name: local_name.clone(),
                local_name_span: local_name_span.clone(),
            }
        };

        // Expect `from`
        if !matches!(self.peek(), Token::Identifier(n) if n == "from") {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `from` after the import name.",
                "Write `` import utils from `services/utils` ``.",
                "`from` specifies which module to import from.",
            ));
            return None;
        }
        self.advance(); // consume `from`

        let (source, source_span) = self.parse_import_path()?;

        let end = self.current_span().end;
        Some(ImportDecl {
            kind: ImportKind::Namespace {
                local_name: final_local_name.local_name,
                local_name_span: final_local_name.local_name_span,
            },
            source,
            source_span,
            span: SourceSpan::new(self.file, start, end),
        })
    }

    /// Parse `{ name1, name2 as alias } from "path"` — called after `import` consumed.
    fn parse_named_import(&mut self, start: usize) -> Option<ImportDecl> {
        self.advance(); // consume `{`
        let mut import_items = Vec::new();

        loop {
            if matches!(self.peek(), Token::RBrace | Token::Eof) {
                break;
            }
            // Check for wildcard (banned)
            if matches!(self.peek(), Token::Star) {
                let span = self.current_span();
                self.advance();
                self.diags.push(Diagnostic::error(
                    span,
                    "Wildcard imports inside `{` are not allowed.",
                    "List names explicitly: `` import { fetchUser, createUser } from `path` ``.",
                    "Wildcard imports make it unclear where names come from. List what you need.",
                ));
                // Recover to `}`
                while !matches!(self.peek(), Token::RBrace | Token::Eof) {
                    self.advance();
                }
                break;
            }

            let (exported_name, exported_name_span) = match self.peek().clone() {
                Token::Identifier(n) => {
                    let span = self.current_span();
                    self.advance();
                    (n, span)
                }
                _ => {
                    self.diags.push(Diagnostic::error(
                        self.current_span(),
                        "Expected a name inside `import { ... }`.",
                        "Write `` import { fetchUser, createUser } from `path` ``.",
                        "Named imports list the specific names to bring into scope.",
                    ));
                    while !matches!(self.peek(), Token::RBrace | Token::Comma | Token::Eof) {
                        self.advance();
                    }
                    if matches!(self.peek(), Token::Comma) {
                        self.advance();
                    }
                    continue;
                }
            };

            // Optional `as alias`
            let (local_name, local_name_span) = if matches!(self.peek(), Token::Identifier(n) if n == "as")
            {
                self.advance(); // consume `as`
                match self.peek().clone() {
                    Token::Identifier(alias) => {
                        let span = self.current_span();
                        self.advance();
                        (alias, span)
                    }
                    _ => {
                        self.diags.push(Diagnostic::error(
                            self.current_span(),
                            "Expected a name after `as` to bind the import to.",
                            "Write `` import { fetchUser as getUser } from `path` ``.",
                            "`as` gives the imported name a different local name in this file.",
                        ));
                        (exported_name.clone(), exported_name_span.clone())
                    }
                }
            } else {
                (exported_name.clone(), exported_name_span.clone())
            };

            import_items.push(ImportItem {
                exported_name,
                exported_name_span,
                local_name,
                local_name_span,
            });

            if matches!(self.peek(), Token::Comma) {
                self.advance();
            } else {
                break;
            }
        }

        self.expect(&Token::RBrace);

        // Expect `from`
        if !matches!(self.peek(), Token::Identifier(n) if n == "from") {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `from` after `import { ... }`.",
                "Write `` import { fetchUser } from `services/users` ``.",
                "`from` specifies which module to import from.",
            ));
            return None;
        }
        self.advance(); // consume `from`

        let (source, source_span) = self.parse_import_path()?;

        let end = self.current_span().end;
        Some(ImportDecl {
            kind: ImportKind::Named(import_items),
            source,
            source_span,
            span: SourceSpan::new(self.file, start, end),
        })
    }

    /// Parse the path string after `from`. Validates: no relative paths, backtick form.
    fn parse_import_path(&mut self) -> Option<(String, SourceSpan)> {
        // Yinz import paths use backtick strings: `import { foo } from `services/users``
        // Accept either backtick or a simple identifier-like string.
        match self.peek().clone() {
            Token::BacktickString(bytes) => {
                let span = self.current_span();
                self.advance();
                let path = String::from_utf8_lossy(&bytes).to_string();
                // Reject relative paths
                if path.starts_with("./") || path.starts_with("../") {
                    self.diags.push(Diagnostic::error(
                        span.clone(),
                        "Import paths must be project-root relative, not relative paths.",
                        format!(
                            "Write `{}` instead of `{}`.",
                            path.trim_start_matches("./").trim_start_matches("../"),
                            path
                        ),
                        "Yinz uses project-root paths so moving a file never breaks imports.",
                    ));
                    return None;
                }
                Some((path, span))
            }
            Token::StringLit(bytes) => {
                let span = self.current_span();
                self.advance();
                let path = String::from_utf8_lossy(&bytes).to_string();
                if path.starts_with("./") || path.starts_with("../") {
                    self.diags.push(Diagnostic::error(
                        span.clone(),
                        "Import paths must be project-root relative, not relative paths.",
                        format!(
                            "Write `{}` instead of `{}`.",
                            path.trim_start_matches("./").trim_start_matches("../"),
                            path
                        ),
                        "Yinz uses project-root paths so moving a file never breaks imports.",
                    ));
                    return None;
                }
                Some((path, span))
            }
            _ => {
                // Try to reconstruct what the user probably meant — consume identifier/slash/dot
                // tokens to form the path so we can suggest the correct syntax.
                let span = self.current_span();
                let mut guessed = String::new();
                while matches!(
                    self.peek(),
                    Token::Identifier(_)
                        | Token::Slash
                        | Token::Dot
                        | Token::LBracket
                        | Token::RBracket
                ) {
                    match self.peek().clone() {
                        Token::Identifier(n) => {
                            guessed.push_str(&n);
                            self.advance();
                        }
                        Token::Slash => {
                            guessed.push('/');
                            self.advance();
                        }
                        Token::Dot => {
                            guessed.push('.');
                            self.advance();
                        }
                        _ => {
                            self.advance();
                        }
                    }
                }
                let suggestion = if guessed.is_empty() {
                    "import { Symbol } from `shared/contracts/symbol.contracts`".to_string()
                } else {
                    // Strip any .ynz suffix the user included
                    let path = guessed.trim_end_matches(".ynz");
                    format!("import {{ ... }} from `{path}`")
                };
                self.diags.push(Diagnostic::error(
                    span,
                    "Import paths must be backtick strings.",
                    suggestion,
                    "Paths are project-root-relative without the `.ynz` suffix. Example: import {{ Symbol }} from `shared/contracts/symbol.contracts`",
                ));
                None
            }
        }
    }

    /// Parse `export { foo, bar as baz } from "path"`.
    fn parse_reexport(&mut self, start: usize) -> Option<ReExport> {
        self.advance(); // consume `{`
        let mut re_items = Vec::new();

        loop {
            if matches!(self.peek(), Token::RBrace | Token::Eof) {
                break;
            }
            let (name, name_span) = match self.peek().clone() {
                Token::Identifier(n) => {
                    let span = self.current_span();
                    self.advance();
                    (n, span)
                }
                _ => {
                    self.diags.push(Diagnostic::error(
                        self.current_span(),
                        "Expected a name in `export { ... }`.",
                        "Write `` export { fetchUser, createUser } from `services/users` ``.",
                        "Re-exports list the names to expose from a source module.",
                    ));
                    while !matches!(self.peek(), Token::RBrace | Token::Comma | Token::Eof) {
                        self.advance();
                    }
                    if matches!(self.peek(), Token::Comma) {
                        self.advance();
                    }
                    continue;
                }
            };
            let alias = if matches!(self.peek(), Token::Identifier(n) if n == "as") {
                self.advance();
                match self.peek().clone() {
                    Token::Identifier(a) => {
                        let s = self.current_span();
                        self.advance();
                        Some((a, s))
                    }
                    _ => None,
                }
            } else {
                None
            };
            re_items.push(ReExportItem {
                name,
                name_span,
                alias,
            });
            if matches!(self.peek(), Token::Comma) {
                self.advance();
            } else {
                break;
            }
        }
        self.expect(&Token::RBrace);

        if !matches!(self.peek(), Token::Identifier(n) if n == "from") {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `from` after `export { ... }`.",
                "Write `` export { fetchUser } from `services/users` ``.",
                "`from` specifies which module to re-export names from.",
            ));
            return None;
        }
        self.advance(); // consume `from`

        let (source, source_span) = self.parse_import_path()?;
        let end = self.current_span().end;
        Some(ReExport {
            items: re_items,
            source,
            source_span,
            span: SourceSpan::new(self.file, start, end),
        })
    }

    /// Parse `const NAME [: Type] = value` (top-level, no `let`).
    fn parse_const_decl(&mut self) -> Option<ConstDecl> {
        let start = self.current_span().start;
        self.advance(); // consume `const`

        let (name, name_span) = match self.peek().clone() {
            Token::Identifier(n) => {
                let span = self.current_span();
                self.advance();
                (n, span)
            }
            _ => {
                self.diags.push(Diagnostic::error(
                    self.current_span(),
                    "Expected a constant name after `const`.",
                    "Write `const MAX_HEALTH = 100` or `export const MAX_HEALTH = 100`.",
                    "Top-level constants must have a name.",
                ));
                return None;
            }
        };

        let ty = if matches!(self.peek(), Token::Colon) {
            self.advance(); // consume `:`
            Some(self.parse_type())
        } else {
            None
        };

        if self.expect(&Token::Eq).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `=` after the constant name.",
                "Write `const MAX_HEALTH = 100`.",
                "Constants must have a value assigned with `=`.",
            ));
            return None;
        }

        let value = self.parse_expr(0);
        let end = self.current_span().end;
        Some(ConstDecl {
            name,
            name_span,
            ty,
            value,
            is_exported: false, // set to true by parse_export_item
            span: SourceSpan::new(self.file, start, end),
            doc: None, // set by parse_module / parse_export_item_with_doc
        })
    }

    fn parse_function_decl(&mut self) -> Option<FunctionDecl> {
        let start_span = self.current_span();
        self.advance(); // consume `function`

        // Name
        let (name, name_span) = match self.peek().clone() {
            Token::Identifier(n) => {
                let span = self.current_span();
                self.advance();
                (n, span)
            }
            _ => {
                self.diags.push(Diagnostic::error(
                    self.current_span(),
                    "Expected a function name after `function`.",
                    "Write the function name: `function myFunction() -> Nothing { }`",
                    "Every function needs a name so it can be called from other places.",
                ));
                self.recover_to_rbrace();
                return None;
            }
        };

        // Optional `<T, U>` type-param list
        let generics = self.parse_generic_params();

        // `(`
        if self.expect(&Token::LParen).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                format!("Expected `(` after function name `{name}`."),
                format!("Write `function {name}()`."),
                "The parentheses are where parameters go. Even with no parameters, they are required.",
            ));
            self.recover_to_rbrace();
            return None;
        }

        let params = self.parse_params(&name)?;

        // `->`
        if self.expect(&Token::Arrow).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                format!("Missing return type on `{name}`."),
                format!("Add `-> Nothing` after the parentheses: `function {name}() -> Nothing`"),
                "Every function in Yinz declares what it returns. Use `-> Nothing` for functions that don't return a value.",
            ));
            self.recover_to_rbrace();
            return None;
        }

        let return_type_start = self.current_span().start;
        let inner_ty = self.parse_type();

        // M7: `-> T errors` — the `errors` keyword after the return type marks
        // this function as fallible. Wrap the inner type in Type::ErrorCapable.
        let (return_type, errors_capable) = if matches!(self.peek(), Token::Errors) {
            let errors_tok_span = self.current_span();
            self.advance(); // consume `errors`
            let full_span = SourceSpan::new(self.file, return_type_start, errors_tok_span.end);
            (
                Type::ErrorCapable {
                    inner: Box::new(inner_ty),
                    span: full_span,
                },
                true,
            )
        } else {
            (inner_ty, false)
        };

        // `{`
        if self.expect(&Token::LBrace).is_none() {
            let span = self.current_span();
            self.diags.push(Diagnostic::error(
                span,
                format!("Expected `{{` to open the body of `{name}`."),
                format!("function {name}() -> Nothing {{ ... }}"),
                "Function bodies start with `{` and end with `}`.",
            ));
            return None;
        }

        let body = self.parse_block();

        let end = self.current_span();
        Some(FunctionDecl {
            name,
            generics,
            params,
            return_type,
            body,
            span: SourceSpan::new(self.file, start_span.start, end.end),
            name_span,
            errors_capable,
            is_exported: false, // set to true by parse_module when `export` precedes
            doc: None,          // set by parse_module when preceded by `///` lines
        })
    }

    fn parse_type(&mut self) -> Type {
        self.parse_type_at_depth(0)
    }

    /// Same as `parse_type` (union-type `|` collection included), but starting from an
    /// explicit nesting depth instead of hardcoding a fresh root (0). Any type-parsing
    /// entry point that is itself NESTED inside another type being parsed (e.g. an
    /// anonymous inline shape type's field types) MUST route through this — calling the
    /// depth-0 `parse_type()` from inside a type would silently bypass the 16-level
    /// generic-nesting cap.
    fn parse_type_at_depth(&mut self, depth: u8) -> Type {
        let start = self.current_span().start;
        let first_token = self.pos;
        let first = self.parse_type_with_depth(depth);

        if !matches!(self.peek(), Token::Or | Token::Pipe) {
            return first;
        }
        let mut variants = vec![first];
        let mut first_pipe: Option<SourceSpan> = None;
        while matches!(self.peek(), Token::Or | Token::Pipe) {
            self.advance_past_union_joiner(&mut first_pipe);
            let next = self.parse_type_with_depth(depth);
            variants.push(next);
        }
        if let Some(pipe_span) = first_pipe {
            let union_with_or = type_tokens_as_yinz_source(&self.tokens[first_token..self.pos]);
            self.diags.push(pipe_union_error(pipe_span, &union_with_or));
        }
        let end = self.current_span().start;
        Type::Union {
            variants,
            span: SourceSpan::new(self.file, start, end),
        }
    }

    fn parse_type_with_depth(&mut self, depth: u8) -> Type {
        if depth > 16 {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Generic type nesting exceeds 16 levels.",
                "Simplify the type — for example, break the cycle with `Maybe<Node<T>>` instead of nesting further.",
                "Deeply nested generic types are almost always caused by an accidental cycle. 16 levels is far more than any real type should need.",
            ));
            return Type::Error;
        }

        match self.peek().clone() {
            Token::Sensitive => {
                // `sensitive T` — type modifier wrapping the inner type.
                // Only wraps `string` in v0.1 (enforced by typeck, not the parser).
                self.advance(); // consume `sensitive`
                let inner = self.parse_type_with_depth(depth + 1);
                Type::Sensitive(Box::new(inner))
            }
            Token::Dynamic => {
                self.advance(); // consume `dynamic`
                let span = self.current_span();
                match self.peek().clone() {
                    Token::Identifier(contract) => {
                        let contract_span = span;
                        self.advance();
                        Type::Dynamic {
                            contract,
                            span: contract_span,
                        }
                    }
                    _ => {
                        self.diags.push(Diagnostic::error(
                            self.current_span(),
                            "Expected a contract name after `dynamic`.",
                            "Write `dynamic Foo` where `Foo` is a shape that declares contract signatures.",
                            "`dynamic` enables runtime dispatch — it must name the contract the value follows.",
                        ));
                        Type::Error
                    }
                }
            }
            Token::SelfType => {
                let span = self.current_span();
                self.advance();
                Type::SelfType { span }
            }
            Token::Identifier(written_name) => {
                let span = self.current_span();
                self.record_type_name(&span);
                self.advance();
                // An old lowercase spelling (`int`) is taught, then read as its PascalCase
                // name so one wrong word does not cascade into more errors.
                let name = match pascal_case_name_for_old_builtin_type(&written_name) {
                    Some(pascal_case_name) => {
                        if let Some(teaching_error) =
                            old_builtin_type_name_diagnostic(span.clone(), &written_name)
                        {
                            self.diags.push(teaching_error);
                        }
                        pascal_case_name.to_string()
                    }
                    None => written_name,
                };
                match name.as_str() {
                    "Int" => Type::Int,
                    "Float" => Type::Float,
                    "Boolean" => Type::Bool,
                    "Nothing" => Type::Nothing,
                    "Number" => self.parse_number_type(),
                    "Maybe" => self.parse_maybe_type(span, depth),
                    _ => {
                        if matches!(self.peek(), Token::Lt) {
                            self.parse_generic_type(name, span, depth)
                        } else {
                            Type::Named(name, span)
                        }
                    }
                }
            }
            // `{` in type position = anonymous inline shape: `field: { name: T\n age: int }`
            // Unambiguous — `{` has no other meaning in a type annotation.
            Token::LBrace => {
                let start = self.current_span().start;
                self.advance(); // consume `{`
                let mut fields = Vec::new();
                loop {
                    match self.peek() {
                        Token::RBrace => {
                            self.advance();
                            break;
                        }
                        Token::Eof => {
                            self.diags.push(Diagnostic::error(
                                self.eof_span(),
                                "Missing `}` to close this inline shape type.",
                                "Add `}` after the last field.",
                                "Every `{` in an inline shape type must be matched with a `}`.",
                            ));
                            break;
                        }
                        Token::Comma => {
                            // Allow optional commas between fields.
                            self.advance();
                        }
                        Token::Hidden => {
                            let hidden_span = self.current_span();
                            self.advance(); // consume `hidden`
                            self.diags.push(Diagnostic::error(
                                hidden_span,
                                "Inline shape types cannot have `hidden` fields.",
                                "Move this to a named `shape` declaration, or drop the `hidden` modifier.",
                                "Hidden fields are file-private — they only make sense for shapes other code in the same file refers to by name. An inline shape is anonymous and one-off; `hidden` has no observable effect.",
                            ));
                        }
                        _ => {
                            let field_start = self.current_span().start;
                            // This field's type is nested ONE level deeper than the
                            // anonymous shape type itself — thread depth + 1 so a
                            // `{ a: { a: { ... } } }` chain hits the 16-level cap instead
                            // of resetting to depth 0 on every nested field (the bypass
                            // that let `{ a: { a: ... } }` nesting overflow the stack past
                            // the cap).
                            if let Some(field) =
                                self.parse_field_decl(false, field_start, depth + 1)
                            {
                                fields.push(field);
                            } else {
                                // parse_field_decl failed but didn't advance — skip the token
                                // to avoid an infinite loop.
                                self.advance();
                            }
                        }
                    }
                }
                let end = self
                    .tokens
                    .get(self.pos.saturating_sub(1))
                    .map(|s| s.span.end)
                    .unwrap_or(start);
                Type::AnonShape {
                    fields,
                    span: SourceSpan::new(self.file, start, end),
                }
            }

            _ => {
                self.diags.push(Diagnostic::error(
                    self.current_span(),
                    "Expected a type here.",
                    "Use `Nothing`, `Int`, `Float`, `Number`, `Boolean`, `Maybe<T>`, `Array<T>`, `dynamic Foo`, `Self`, or a type name.",
                    "Types tell Yinz what kind of value a variable holds or a function produces.",
                ));
                Type::Error
            }
        }
    }

    /// Parse `maybe<T>` — called after `maybe` identifier has been consumed.
    fn parse_maybe_type(&mut self, maybe_start_span: SourceSpan, depth: u8) -> Type {
        if self.expect(&Token::Lt).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "`Maybe` requires a type argument.",
                "Write `Maybe<T>` — for example, `Maybe<Int>` or `Maybe<Player>`.",
                "`Maybe<T>` is the Yinz optional type. It must have exactly one type argument.",
            ));
            return Type::Error;
        }

        let inner = self.parse_type_with_depth(depth + 1);

        if self.expect(&Token::Gt).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Missing `>` to close `Maybe<T>`.",
                "Write `Maybe<T>` — close the angle bracket after the type.",
                "Every `<` in a `Maybe<T>` must be matched with a `>`.",
            ));
            return Type::Error;
        }

        let end = self
            .tokens
            .get(self.pos.saturating_sub(1))
            .map(|s| s.span.end)
            .unwrap_or(maybe_start_span.start);
        Type::Maybe {
            inner: Box::new(inner),
            span: SourceSpan::new(self.file, maybe_start_span.start, end),
        }
    }

    /// Parse a generic type instantiation `Name<T, U, ...>` — called after the name
    /// has been consumed and `<` is the current token.
    fn parse_generic_type(&mut self, name: String, name_span: SourceSpan, depth: u8) -> Type {
        self.advance(); // consume `<`

        let mut args = Vec::new();

        loop {
            match self.peek() {
                Token::Gt | Token::GtGt | Token::Eof => break,
                Token::Comma => {
                    self.advance();
                }
                // `fixed<T, N>`: a whole number in the argument list is a length. Whether this
                // generic may take one is typeck's call (`fixed` only), so every generic parses it.
                Token::IntLit(length) if *length >= 0 => {
                    let value = *length as u64;
                    let span = self.current_span();
                    self.advance();
                    args.push(Type::Length { value, span });
                    if !matches!(self.peek(), Token::Gt | Token::GtGt | Token::Comma) {
                        self.diags.push(Diagnostic::error(
                            self.current_span(),
                            "Expected `,` or `>` after the length in a generic type argument list.",
                            "Close the list with `>`: `Fixed<Int, 4>`.",
                            "Generic type arguments are comma-separated and the list ends with `>`.",
                        ));
                        break;
                    }
                }
                _ => {
                    args.push(self.parse_type_with_depth(depth + 1));
                    if !matches!(self.peek(), Token::Gt | Token::GtGt | Token::Comma) {
                        self.diags.push(Diagnostic::error(
                            self.current_span(),
                            "Expected `,` or `>` in generic type argument list.",
                            "Separate type arguments with `,`: `Pair<Int, String>`. Close with `>`.",
                            "Generic type arguments are comma-separated and the list ends with `>`.",
                        ));
                        // Recover to `>` or something sane
                        while !matches!(
                            self.peek(),
                            Token::Gt | Token::GtGt | Token::RBrace | Token::Eof | Token::LParen
                        ) {
                            self.advance();
                        }
                        break;
                    }
                }
            }
        }

        // Close the inner `>`. When we see `>>`, split it: consume one `>` here (by setting
        // pending_gt) and leave the other for the outer parse_generic_type to consume.
        let closed = match self.peek() {
            Token::Gt => {
                self.advance();
                true
            }
            Token::GtGt => {
                // Split `>>` into two `>` tokens. Advance past the `>>` (consuming it fully),
                // then mark pending_gt so the outer parse_generic_type's next peek() returns
                // a synthetic `Gt` that advance() will consume by just clearing the flag.
                self.advance(); // pos moves past the `>>` token
                self.pending_gt = true;
                true
            }
            _ => false,
        };
        if !closed {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                format!("Missing `>` to close `{name}<...>`."),
                format!("Write `{name}<T>` — close the angle bracket after the type arguments."),
                "Every `<` in a generic type must be matched with a `>`.",
            ));
            return Type::Error;
        }

        let type_start = name_span.start;
        let end = self
            .tokens
            .get(self.pos.saturating_sub(1))
            .map(|s| s.span.end)
            .unwrap_or(type_start);
        Type::Generic {
            name,
            name_span,
            args,
            span: SourceSpan::new(self.file, type_start, end),
        }
    }

    /// Parse `number`, `number<N>`, or legacy `number[N]` (migration redirect).
    ///
    /// Called after `number` has already been consumed.
    /// - Bare `number` → 34-digit precision (default).
    /// - `number<N>` → validated precision N ∈ 1..=4096; non-34 deferred until M8 bignum.
    /// - `number[N]` → three-part migration diagnostic; returns `Type::Error`.
    fn parse_number_type(&mut self) -> Type {
        match self.peek() {
            Token::LBracket => {
                // Legacy number[N] syntax — teach the migration.
                let bracket_span = self.current_span();
                self.advance(); // consume `[`
                                // Consume the body up to `]` for error recovery.
                while !matches!(self.peek(), Token::RBracket | Token::RBrace | Token::Eof) {
                    self.advance();
                }
                let _ = self.expect(&Token::RBracket);
                self.diags.push(Diagnostic::error(
                    bracket_span,
                    "Use angle brackets for `Number<N>`, not square brackets.",
                    "Write `Number<100>` instead of `Number[100]`.",
                    "M5 unified all generic syntax — Array<T>, Map<K,V>, Number<N> — on `<>`. Square brackets are now index access only.",
                ));
                Type::Error
            }
            Token::Lt => {
                self.advance(); // consume `<`

                let precision = match self.peek().clone() {
                    Token::IntLit(n) if n > 0 && n <= 4096 => {
                        let p = n as u32;
                        self.advance();
                        p
                    }
                    Token::IntLit(written_precision) => {
                        self.diags.push(out_of_precision_literal_error(
                            self.current_span(),
                            written_precision,
                        ));
                        while !matches!(self.peek(), Token::Gt | Token::RBrace | Token::Eof) {
                            self.advance();
                        }
                        let _ = self.expect(&Token::Gt);
                        return Type::Error;
                    }
                    _ => {
                        self.diags.push(Diagnostic::error(
                            self.current_span(),
                            "Expected a precision value between 1 and 4096 inside `Number<N>`.",
                            "Write `Number<34>` for the default 34-digit decimal.",
                            "The number in `Number<N>` sets how many decimal digits of precision you get.",
                        ));
                        // Consume to `>` to recover.
                        while !matches!(self.peek(), Token::Gt | Token::RBrace | Token::Eof) {
                            self.advance();
                        }
                        let _ = self.expect(&Token::Gt);
                        return Type::Error;
                    }
                };

                if self.expect(&Token::Gt).is_none() {
                    self.diags.push(Diagnostic::error(
                        self.current_span(),
                        "Expected `>` to close `Number<N>`.",
                        "Write `Number<34>` — close the angle bracket after the precision.",
                        "The angle bracket must be closed to complete the type.",
                    ));
                    return Type::Error;
                }

                // M8 P6: all precisions 1..=4096 are now valid. The N != 34 deferral
                // (which pointed to M8) is lifted now that bignum ships.
                Type::Number { precision }
            }
            _ => Type::Number { precision: 34 },
        }
    }

    fn parse_block(&mut self) -> Block {
        let start = self.current_span();

        // F2: cap statement/block nesting at 256 (mirrors the expression-depth guard
        // below). Checked BEFORE incrementing block_depth / recursing, so a pathological
        // input never grows the call stack past this point.
        if self.block_depth >= 256 {
            return self.parse_block_depth_overflow(start);
        }

        self.block_depth += 1;
        let mut stmts = Vec::new();
        // Defense-in-depth: 10 000-iteration cap catches any future forward-progress
        // regression before it silently hangs CI. The real forward-progress guarantee
        // is the `pos_before` check below; this cap is a tripwire, not the fix.
        let mut iter_budget = 10_000usize;

        let result = loop {
            debug_assert!(
                {
                    iter_budget = iter_budget.saturating_sub(1);
                    iter_budget > 0
                },
                "parse_block: iteration budget exhausted — missing forward-progress guarantee (file bug, not user bug)"
            );

            match self.peek() {
                Token::RBrace => {
                    let end = self.current_span();
                    self.advance(); // consume `}`
                    break Block {
                        stmts,
                        span: SourceSpan::new(self.file, start.start, end.end),
                    };
                }
                Token::Eof => {
                    self.diags.push(Diagnostic::error(
                        self.eof_span(),
                        "Missing closing `}` for this block.",
                        "Add `}` at the end of the function body.",
                        "Every `{` must be matched with a `}`. The compiler reached the end of the file before finding it.",
                    ));
                    break Block {
                        stmts,
                        span: SourceSpan::new(self.file, start.start, self.eof_span().end),
                    };
                }
                _ => {
                    let pos_before = self.pos;
                    if let Some(stmt) = self.parse_stmt() {
                        stmts.push(stmt);
                    }
                    // Forward-progress guarantee: parse_atom intentionally avoids consuming
                    // statement-boundary tokens (Token::Function, Token::Options, etc.) so the
                    // enclosing block can see them. But parse_stmt's default arm wraps them in
                    // Stmt::Expr(Expr::Error) without advancing — causing an infinite loop here.
                    // If parse_stmt returned without moving the cursor, skip one token.
                    if self.pos == pos_before {
                        self.advance();
                    }
                }
            }
        };
        self.block_depth -= 1;
        result
    }

    /// F2 overflow path: emit the teaching diagnostic once, then resync PAST this
    /// block's body with a flat (non-recursive) brace-counting scan instead of
    /// continuing to recurse through `parse_stmt`/`parse_if`/etc. A recursive skip
    /// would just move the stack overflow from "one frame per nested block" to "one
    /// frame per skipped nested brace" — the whole point is a flat loop here.
    fn parse_block_depth_overflow(&mut self, start: SourceSpan) -> Block {
        let span = self.current_span();
        if !self.nesting_too_deep_reported {
            self.nesting_too_deep_reported = true;
            // The WHAT/WHAT-INSTEAD/WHY text has exactly one home — the
            // `StatementNestingTooDeep` `[[diagnostic_template]]` entry in
            // registry/features.toml — rendered here instead of a hand-duplicated copy
            // that drifted from the registry.
            let (what, what_instead, why) = ynz_registry::diagnostic_template_parts(
                "StatementNestingTooDeep",
                &Default::default(),
            )
            .expect("registry missing diagnostic_template 'StatementNestingTooDeep'");
            self.diags
                .push(Diagnostic::error(span, what, what_instead, why));
        }
        self.skip_balanced_braces();
        let end = self.current_span();
        Block {
            stmts: vec![],
            span: SourceSpan::new(self.file, start.start, end.end),
        }
    }

    /// Flat (non-recursive) brace-counting scan that consumes tokens until the CURRENT
    /// open `{` (already assumed depth 1 — the caller has consumed it, or is standing
    /// just past it) is balanced by its matching `}`, or EOF. Shared by
    /// `parse_block_depth_overflow` (F2 recovery) and `parse_stmt`'s `Token::Shape |
    /// Token::Base` in-function-body recovery arm — both previously duplicated this exact
    /// loop (SHOULD-FIX #4, Phase A3 fix-round).
    fn skip_balanced_braces(&mut self) {
        let mut depth = 1usize;
        while depth > 0 && !matches!(self.peek(), Token::Eof) {
            match self.peek() {
                Token::LBrace => {
                    depth += 1;
                    self.advance();
                }
                Token::RBrace => {
                    depth -= 1;
                    self.advance();
                }
                _ => {
                    self.advance();
                }
            }
        }
    }

    fn parse_stmt(&mut self) -> Option<Stmt> {
        match self.peek() {
            Token::Let | Token::Const => Some(self.parse_let_or_const()),
            Token::Identifier(_) if *self.peek_ahead(1) == Token::Eq => Some(self.parse_assign()),
            Token::If => Some(self.parse_if()),
            Token::When => Some(self.parse_when()),
            Token::While => Some(self.parse_while()),
            Token::For => Some(self.parse_for()),
            Token::Return => Some(self.parse_return()),
            Token::Shape | Token::Base => {
                let span = self.current_span();
                self.diags.push(Diagnostic::error(
                    span,
                    "Shape declarations are not allowed inside function bodies.",
                    "Move the `shape` declaration to the top level of the file, before the function that uses it.",
                    "Shapes are type declarations — they define a data layout the whole file can use. Moving it to the top level also makes it available to other functions in the file.",
                ));
                self.advance(); // consume `shape` or `base`
                while !matches!(self.peek(), Token::LBrace | Token::Eof) {
                    self.advance();
                }
                if matches!(self.peek(), Token::LBrace) {
                    self.advance(); // consume `{`
                    self.skip_balanced_braces();
                }
                None
            }
            _ => {
                // Parse the expression; if it resolves to a FieldAccess followed by
                // `=`, it becomes a FieldAssign. Otherwise it's a bare expression stmt.
                let expr = self.parse_expr(0);
                if matches!(self.peek(), Token::Eq) {
                    if matches!(expr, Expr::FieldAccess { .. }) {
                        let eq_span = self.current_span();
                        self.advance(); // consume `=`
                        let value = self.parse_expr(0);
                        let span = SourceSpan::new(self.file, expr.span().start, value.span().end);
                        let _ = eq_span;
                        return Some(Stmt::FieldAssign {
                            target: Box::new(expr),
                            value,
                            span,
                        });
                    }
                    if let Expr::IndexAccess {
                        receiver, index, ..
                    } = expr
                    {
                        self.advance(); // consume `=`
                        let value = self.parse_expr(0);
                        let span =
                            SourceSpan::new(self.file, receiver.span().start, value.span().end);
                        return Some(Stmt::IndexAssign {
                            receiver,
                            index,
                            value,
                            span,
                        });
                    }
                    // Something else followed by `=` — error
                    let span = self.current_span();
                    self.diags.push(Diagnostic::error(
                        span.clone(),
                        "The left side of `=` must be a variable name, a field access, or an index expression.",
                        "Write `name = value`, `value.field = newValue`, or `arr[i] = newValue`.",
                        "Only named locations (variables, fields, and indexed positions) can be assigned to.",
                    ));
                    self.advance(); // consume `=`
                    let _ = self.parse_expr(0); // consume RHS for recovery
                    return Some(Stmt::Expr(Expr::Error(span)));
                }
                Some(Stmt::Expr(wrap_bare_sleep_in_implicit_wait(expr)))
            }
        }
    }

    fn parse_let_or_const(&mut self) -> Stmt {
        let start = self.current_span();
        let is_const = matches!(self.peek(), Token::Const);
        let kw = if is_const { "const" } else { "let" };
        self.advance(); // consume `let` or `const`

        // Name
        let (name, name_span) = match self.peek().clone() {
            Token::Identifier(n) => {
                let span = self.current_span();
                self.advance();
                (n, span)
            }
            _ => {
                let span = self.current_span();
                self.diags.push(Diagnostic::error(
                    span.clone(),
                    format!("Expected a variable name after `{kw}`."),
                    format!("Write: `{kw} name = value`"),
                    "Variable declarations need a name to bind the value to.",
                ));
                // Don't consume — let the enclosing block see the boundary token.
                return Stmt::Expr(Expr::Error(span));
            }
        };

        // Optional `: type`
        let ty = if matches!(self.peek(), Token::Colon) {
            self.advance(); // consume `:`
            Some(self.parse_type())
        } else {
            None
        };

        // `=`
        if self.expect(&Token::Eq).is_none() {
            let span = self.current_span();
            self.diags.push(Diagnostic::error(
                span.clone(),
                format!("`{name}` declaration is missing `=`."),
                format!("Write: `{kw} {name} = value`"),
                "Variable declarations must assign an initial value.",
            ));
            return Stmt::Let {
                is_const,
                name,
                name_span: name_span.clone(),
                ty,
                value: Expr::Error(span),
                span: name_span,
            };
        }

        let value = self.parse_expr(0);
        let end = value.span().end;
        Stmt::Let {
            is_const,
            name,
            name_span,
            ty,
            value,
            span: SourceSpan::new(self.file, start.start, end),
        }
    }

    fn parse_assign(&mut self) -> Stmt {
        let (target, target_span) = match self.peek().clone() {
            Token::Identifier(n) => {
                let span = self.current_span();
                self.advance();
                (n, span)
            }
            _ => unreachable!("parse_assign called without Identifier token"),
        };
        let start = target_span.start;
        self.advance(); // consume `=`
        let value = self.parse_expr(0);
        let end = value.span().end;
        Stmt::Assign {
            target,
            target_span,
            value,
            span: SourceSpan::new(self.file, start, end),
        }
    }

    /// Parse a parameter list `(p1: T1, p2: T2, ...)` for a function declaration.
    ///
    /// Returns `None` (fatal, recovery attempted) only if `)` cannot be found
    /// at all. Otherwise always returns `Some(params)`, which may be empty.
    fn parse_params(&mut self, fn_name: &str) -> Option<Vec<Param>> {
        if self.expect(&Token::RParen).is_some() {
            return Some(Vec::new());
        }

        let mut params: Vec<Param> = Vec::new();
        let mut seen_names: std::collections::HashSet<String> = std::collections::HashSet::new();

        loop {
            if matches!(self.peek(), Token::RParen | Token::Eof | Token::RBrace) {
                break;
            }

            // Optional ownership modifier: `share`, `lend`, or `give` before the param name.
            // Also handles `share self`, `lend self`, `give self` receiver parameters.
            let ownership = if let Token::Identifier(kw) = self.peek().clone() {
                match kw.as_str() {
                    "share" => {
                        self.advance();
                        Some(OwnershipModifier::Share)
                    }
                    "lend" => {
                        self.advance();
                        Some(OwnershipModifier::Lend)
                    }
                    "give" => {
                        self.advance();
                        Some(OwnershipModifier::Give)
                    }
                    _ => None,
                }
            } else {
                None
            };

            // Parse `name: Type` — `self` (SelfValue token) is valid as the receiver name.
            let param_start = self.current_span().start;
            let (param_name, name_span) = match self.peek().clone() {
                Token::Identifier(n) => {
                    let span = self.current_span();
                    self.advance();
                    (n, span)
                }
                Token::SelfValue => {
                    let span = self.current_span();
                    self.advance();
                    ("self".to_string(), span)
                }
                _ => {
                    self.diags.push(Diagnostic::error(
                        self.current_span(),
                        format!("Expected a parameter name in `{fn_name}`'s parameter list."),
                        format!("Write `name: Type`, e.g. `function {fn_name}(x: Int, y: String)`"),
                        "Each parameter needs a name and a type so the function body can use it.",
                    ));
                    // Recover to `)` or `}`
                    while !matches!(
                        self.peek(),
                        Token::RParen | Token::Comma | Token::RBrace | Token::Eof
                    ) {
                        self.advance();
                    }
                    let _ = self.expect(&Token::Comma);
                    continue;
                }
            };

            if self.expect(&Token::Colon).is_none() {
                self.diags.push(Diagnostic::error(
                    self.current_span(),
                    format!("Expected `:` after parameter name `{param_name}`."),
                    format!("Write `{param_name}: Type`, e.g. `{param_name}: Int`"),
                    "The `:` separates the parameter name from its type.",
                ));
                while !matches!(
                    self.peek(),
                    Token::RParen | Token::Comma | Token::RBrace | Token::Eof
                ) {
                    self.advance();
                }
                let _ = self.expect(&Token::Comma);
                continue;
            }

            let ty_start = self.current_span().start;
            let ty = self.parse_type();
            let ty_span = SourceSpan::new(
                self.file,
                ty_start,
                self.tokens
                    .get(self.pos.saturating_sub(1))
                    .map(|s| s.span.end)
                    .unwrap_or(ty_start),
            );
            let param_end = ty_span.end;

            // Duplicate name check
            if !seen_names.insert(param_name.clone()) {
                self.diags.push(Diagnostic::error(
                    name_span.clone(),
                    format!("Duplicate parameter name `{param_name}` in `{fn_name}`."),
                    "Each parameter in a function must have a unique name.",
                    "Two parameters with the same name would make it impossible to tell them apart inside the function body.",
                ));
            }

            params.push(Param {
                name: param_name,
                name_span,
                ownership,
                ty,
                ty_span,
                span: SourceSpan::new(self.file, param_start, param_end),
            });

            // Consume optional `,` — trailing comma is allowed
            if !matches!(self.peek(), Token::RParen) && self.expect(&Token::Comma).is_none() {
                self.diags.push(Diagnostic::error(
                    self.current_span(),
                    "Expected `,` or `)` after parameter.",
                    "Separate parameters with `,`: `function foo(a: Int, b: String)`",
                    "Each parameter must be separated by a comma.",
                ));
                // Recover to `)` or next identifier (another param attempt)
                while !matches!(
                    self.peek(),
                    Token::RParen | Token::RBrace | Token::Eof | Token::Identifier(_)
                ) {
                    self.advance();
                }
            }
        }

        if self.expect(&Token::RParen).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                format!("Missing `)` to close `{fn_name}`'s parameter list."),
                "Add `)` after the last parameter.",
                "Every `(` in a function declaration must be matched with a `)`.",
            ));
            self.recover_to_rbrace();
            return None;
        }

        Some(params)
    }

    fn written_target(&self, first_token: usize, last_token_exclusive: usize) -> String {
        let mut written = String::new();
        for spanned in &self.tokens[first_token..last_token_exclusive] {
            match &spanned.value {
                Token::Identifier(name) => written.push_str(name),
                Token::IntLit(value) => written.push_str(&value.to_string()),
                Token::StringLit(_) | Token::BacktickString(_) | Token::NumberLit(_) => {
                    written.push_str("...")
                }
                other => written.push_str(token_display(other)),
            }
        }
        written
    }

    fn parse_condition(&mut self, keyword: &str) -> Expr {
        let first_token = self.pos;
        let condition = self.parse_expr(0);
        if *self.peek() != Token::Eq {
            return condition;
        }
        let target = self.written_target(first_token, self.pos);
        let equals_sign = self.current_span();
        self.advance();
        let assigned_value = self.parse_expr(0);
        let store_where = if keyword == "while" {
            "before the loop, or inside it"
        } else {
            "before the `if`"
        };
        let vars = std::collections::HashMap::from([
            ("keyword", keyword),
            ("target", target.as_str()),
            ("store_where", store_where),
        ]);
        let (what, what_instead, why) =
            ynz_registry::diagnostic_template_parts("AssignmentInCondition", &vars)
                .expect("registry missing diagnostic_template 'AssignmentInCondition'");
        self.diags.push(Diagnostic::error(
            equals_sign.clone(),
            what,
            what_instead,
            why,
        ));
        let whole_assignment = SourceSpan::new(
            self.file,
            condition.span().start,
            assigned_value.span().end.max(equals_sign.end),
        );
        Expr::Error(whole_assignment)
    }

    /// Parse `if (cond) { body }` (simple).
    ///
    /// Disambiguation: after consuming `if (cond) {`, peek at the first token:
    /// - `}`: empty simple if
    /// - literal or `else` followed by `=>`: an old multi-case `if`, reported as an error
    /// - anything else: simple if (parse statements until `}`)
    fn parse_if(&mut self) -> Stmt {
        let start = self.current_span().start;
        self.advance(); // consume `if`

        if self.expect(&Token::LParen).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `(` after `if`.",
                "Write `if (condition) { ... }` with the condition in parentheses.",
                "The condition of an `if` must be wrapped in parentheses.",
            ));
        }

        let cond = self.parse_condition("if");

        if self.expect(&Token::RParen).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `)` to close the `if` condition.",
                "Write `if (condition) { ... }` — close the parentheses before the `{`.",
                "Every `(` in an `if` condition must be matched with a `)`.",
            ));
        }

        if self.expect(&Token::LBrace).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `{` to open the `if` body.",
                "Write `if (condition) { ... }` with curly braces around the body.",
                "Curly braces are always required in Yinz — `if (cond) stmt` without braces is not valid.",
            ));
            let span = SourceSpan::new(self.file, start, self.current_span().end);
            return Stmt::If {
                cond,
                body: Block {
                    stmts: vec![],
                    span: span.clone(),
                },
                span,
            };
        }

        let block_open = self
            .tokens
            .get(self.pos.saturating_sub(1))
            .map(|s| s.span.start)
            .unwrap_or(start);
        let _ = block_open;

        // Disambiguate: is this simple-if or `when`?
        let is_multi_case = self.peek_is_match_arm_start();

        if is_multi_case {
            self.diags.push(Diagnostic::error(
                SourceSpan::new(self.file, start, start + "if".len()),
                "An `if` block cannot hold `=>` arms.",
                "Write `when` instead of `if`: `when (figure) { is Circle => ... is Square => ... }`.",
                "`if` asks one yes/no question. `when` picks one of several cases, so the arms belong under `when`.",
            ));
            self.parse_match_body(cond, start)
        } else {
            let body = self.parse_block();
            let end = body.span.end;
            Stmt::If {
                cond,
                body,
                span: SourceSpan::new(self.file, start, end),
            }
        }
    }

    fn parse_when(&mut self) -> Stmt {
        let start = self.current_span().start;
        self.advance();

        let has_open_parenthesis = self.expect(&Token::LParen).is_some();
        if !has_open_parenthesis {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `(` after `when`.",
                "Write `when (value) { is Circle => ... }` with the value in parentheses.",
                "The value a `when` picks by must be wrapped in parentheses, the same as in `if (`.",
            ));
        }

        let scrutinee = self.parse_expr(0);

        if has_open_parenthesis && self.expect(&Token::RParen).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `)` to close the `when` value.",
                "Write `when (value) { ... }` and close the parentheses before the `{`.",
                "Every `(` after `when` must be matched with a `)`.",
            ));
        }

        if self.expect(&Token::LBrace).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `{` to open the `when` arms.",
                "Write `when (value) { is Circle => ... }` with curly braces around the arms.",
                "Curly braces are always required in Yinz.",
            ));
            let span = SourceSpan::new(self.file, start, self.current_span().end);
            return Stmt::Match {
                scrutinee,
                arms: vec![],
                else_arm: None,
                span,
            };
        }

        if matches!(self.peek(), Token::RBrace) {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "This `when` has no arms.",
                "Add an arm such as `is Circle => ...` or `else => ...` between the braces.",
                "A `when` picks one of several cases, so it needs at least one case to pick.",
            ));
        }

        self.parse_match_body(scrutinee, start)
    }

    /// True if the current position looks like the start of a `when` arm:
    /// a literal/`else` token followed by `=>`, OR an `is TypeName =>` triple.
    fn peek_is_match_arm_start(&self) -> bool {
        // Value arm: literal or identifier directly followed by `=>`
        let value_arm = matches!(
            self.peek(),
            Token::IntLit(_)
                | Token::NumberLit(_)
                | Token::StringLit(_)
                // test-ratchet: M7 P1 adds BacktickString as a valid match arm pattern
                | Token::BacktickString(_)
                | Token::True
                | Token::False
                | Token::Identifier(_)
                | Token::Else
        ) && *self.peek_ahead(1) == Token::FatArrow;

        // `is Type =>` form: Token::Is followed by a type-name identifier (M6 keyword)
        let is_type_arm =
            matches!(self.peek(), Token::Is) && matches!(self.peek_ahead(1), Token::Identifier(_));

        value_arm || is_type_arm
    }

    /// Parse the body of a `when`: `arms [else_arm] }`.
    ///
    /// Called after `if (scrutinee) {` has been consumed and we've determined
    /// the block is `when` (first token + `=>` pattern).
    fn parse_match_body(&mut self, scrutinee: Expr, start: usize) -> Stmt {
        let mut arms: Vec<MatchArm> = Vec::new();
        let mut else_arm: Option<Block> = None;

        loop {
            match self.peek() {
                Token::RBrace | Token::Eof => break,
                Token::Else => {
                    // `else => { ... }` or `else => stmt`
                    self.advance(); // consume `else`
                    let arrow_span = self.current_span();
                    if self.expect(&Token::FatArrow).is_none() {
                        self.diags.push(Diagnostic::error(
                            self.current_span(),
                            "Expected `=>` after `else` in a `when`.",
                            "Write `else => { ... }` for the default arm.",
                            "The `else` default arm must be followed by `=>` and a block.",
                        ));
                    }
                    let body = self.parse_arm_body();
                    let _ = arrow_span;
                    else_arm = Some(body);
                    // After else_arm, only `}` is valid
                    if !matches!(self.peek(), Token::RBrace | Token::Eof) {
                        self.diags.push(Diagnostic::error(
                            self.current_span(),
                            "The `else =>` arm must be the last arm in a `when`.",
                            "Move `else => ...` to the end of the `when` block.",
                            "The `else` default arm matches anything — having more arms after it would be unreachable.",
                        ));
                        while !matches!(self.peek(), Token::RBrace | Token::Eof) {
                            self.advance();
                        }
                    }
                    break;
                }
                _ if self.peek_is_match_arm_start() => {
                    arms.push(self.parse_match_arm());
                }
                _ => {
                    // Non-arm statement inside a committed `when` block.
                    self.diags.push(Diagnostic::error(
                        self.current_span(),
                        format!(
                            "Inside a `when`, every entry must be a `pattern => body` arm, but found `{}`.",
                            token_display(self.peek())
                        ),
                        "Write `value => { ... }` or `else => { ... }` for each case.",
                        "Once the first `=>` arm is seen, all entries in the block are treated as arms.",
                    ));
                    // Recover: scan to next `=>` or `}`
                    while !matches!(self.peek(), Token::FatArrow | Token::RBrace | Token::Eof) {
                        self.advance();
                    }
                    if matches!(self.peek(), Token::FatArrow) {
                        self.advance(); // consume `=>`
                        let _ = self.parse_arm_body(); // discard recovered body
                    }
                }
            }
        }

        let end = self.current_span().end;
        if self.expect(&Token::RBrace).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Missing `}` to close the `when` block.",
                "Add `}` at the end of the `when` block.",
                "Every `{` must be matched with a `}`.",
            ));
        }

        Stmt::Match {
            scrutinee,
            arms,
            else_arm,
            span: SourceSpan::new(self.file, start, end),
        }
    }

    /// Parse a single `when` arm: `pattern => body`.
    fn parse_match_arm(&mut self) -> MatchArm {
        let pat_start = self.current_span().start;

        // Check for the `is TypeName =>` arm form (M6 — Token::Is is now a real keyword).
        // P2 replaces this deferral with a real implementation; for P1 it preserves the M3 diagnostic.
        // M6 P3b: `is TypeName =>` arm form — full implementation.
        // No longer deferred; parser produces Is(TypePath) and typeck validates.
        if matches!(self.peek(), Token::Is) {
            let is_span = self.current_span();
            self.advance(); // consume `is`
            let type_name = if let Token::Identifier(n) = self.peek().clone() {
                let target_span = self.current_span();
                self.record_type_name(&target_span);
                let n2 = n.clone();
                self.advance();
                n2
            } else {
                self.diags.push(Diagnostic::error(
                    self.current_span(),
                    "Expected a type name after `is` in a `when` arm.",
                    "Write `is Circle =>` where `Circle` is a union variant type.",
                    "`is` in a `when` arm checks which union variant a value is.",
                ));
                String::new()
            };
            self.skip_or_joined_arm_names(&type_name);
            let arrow_span = self.current_span();
            let _ = self.expect(&Token::FatArrow);
            let body = self.parse_arm_body();
            let pat_span = SourceSpan::new(self.file, pat_start, arrow_span.start);
            return MatchArm {
                pattern: MatchPattern {
                    kind: MatchPatternKind::Is(TypePath {
                        name: type_name,
                        span: is_span,
                    }),
                    span: pat_span,
                },
                body,
                arrow_span,
            };
        }

        // Options-variant arm: a bare identifier directly followed by `=>`.
        // Typeck disambiguates at resolution time (options variant vs value expression).
        // `is TypeName =>` arms are handled above; this catches `variantName =>`.
        if let Token::Identifier(v) = self.peek().clone() {
            if *self.peek_ahead(1) == Token::FatArrow {
                let v_span = self.current_span();
                let v_name = v.clone();
                self.advance(); // consume identifier
                let arrow_span = self.current_span();
                let _ = self.expect(&Token::FatArrow);
                let body = self.parse_arm_body();
                let _pat_span = SourceSpan::new(self.file, pat_start, arrow_span.start);
                return MatchArm {
                    pattern: MatchPattern {
                        kind: MatchPatternKind::OptionName(v_name),
                        span: SourceSpan::new(self.file, v_span.start, v_span.end),
                    },
                    body,
                    arrow_span,
                };
            }
        }

        // Value pattern: literal expression followed by `=>`
        let pat_span_start = self.current_span().start;
        let pattern_expr = self.parse_expr(0);
        let pat_span_end = pattern_expr.span().end;
        let pat_span = SourceSpan::new(self.file, pat_span_start, pat_span_end);

        let arrow_span = self.current_span();
        if self.expect(&Token::FatArrow).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `=>` after pattern in a `when`.",
                "Write `pattern => { ... }` for each arm.",
                "The `=>` separates the pattern from the body in a `when` arm.",
            ));
        }

        let body = self.parse_arm_body();
        MatchArm {
            pattern: MatchPattern {
                kind: MatchPatternKind::Value(pattern_expr),
                span: pat_span,
            },
            body,
            arrow_span,
        }
    }

    fn skip_or_joined_arm_names(&mut self, first_name: &str) {
        if !matches!(self.peek(), Token::Or)
            || !names_a_listed_type(self.peek_ahead(1), self.peek_ahead(2))
        {
            return;
        }
        let first_or_span = self.current_span();
        let mut listed_names = vec![first_name.to_string()];
        while matches!(self.peek(), Token::Or)
            && names_a_listed_type(self.peek_ahead(1), self.peek_ahead(2))
        {
            self.advance(); // consume `or`
            if let Token::Identifier(name) = self.peek().clone() {
                let name_span = self.current_span();
                self.record_type_name(&name_span);
                listed_names.push(name);
                self.advance();
            }
        }
        self.diags
            .push(or_in_when_arm_error(first_or_span, &listed_names));
    }

    /// Parse the body of a `when` arm: either `{ stmts }` or a single statement.
    ///
    /// The spec allows both `1 => { print(x) }` and `1 => print(x)` (single stmt).
    fn parse_arm_body(&mut self) -> Block {
        if matches!(self.peek(), Token::LBrace) {
            self.advance(); // consume `{`
            let body = self.parse_block();
            // parse_block already consumed the `}`
            body
        } else {
            // Single statement (no braces)
            let start = self.current_span().start;
            if let Some(stmt) = self.parse_stmt() {
                let end = self.current_span().start;
                Block {
                    stmts: vec![stmt],
                    span: SourceSpan::new(self.file, start, end),
                }
            } else {
                let span = self.current_span();
                Block {
                    stmts: vec![],
                    span,
                }
            }
        }
    }

    fn parse_while(&mut self) -> Stmt {
        let start = self.current_span().start;
        self.advance(); // consume `while`

        if self.expect(&Token::LParen).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `(` after `while`.",
                "Write `while (condition) { ... }` with the condition in parentheses.",
                "The condition of a `while` loop must be wrapped in parentheses.",
            ));
        }

        let cond = self.parse_condition("while");

        if self.expect(&Token::RParen).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `)` to close the `while` condition.",
                "Write `while (condition) { ... }` — close the parentheses before the `{`.",
                "Every `(` in a `while` condition must be matched with a `)`.",
            ));
        }

        if self.expect(&Token::LBrace).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `{` to open the `while` body.",
                "Write `while (condition) { ... }` with curly braces around the body.",
                "Curly braces are always required in Yinz — `while (cond) stmt` without braces is not valid.",
            ));
            let span = SourceSpan::new(self.file, start, self.current_span().end);
            return Stmt::While {
                cond,
                body: Block {
                    stmts: vec![],
                    span: span.clone(),
                },
                span,
            };
        }

        let body = self.parse_block();
        let end = body.span.end;
        Stmt::While {
            cond,
            body,
            span: SourceSpan::new(self.file, start, end),
        }
    }

    fn parse_for(&mut self) -> Stmt {
        let start = self.current_span().start;
        self.advance(); // consume `for`

        if self.expect(&Token::LParen).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `(` after `for`.",
                "Write `for (x in collection) { ... }` with the loop variable in parentheses.",
                "The loop header of a `for` must be wrapped in parentheses.",
            ));
        }

        // M7: `for ((k, v) in m)` tuple-destructure form for map iteration.
        // Detect `(` immediately after the outer `(` — that's the destructure pair.
        if matches!(self.peek(), Token::LParen) {
            return self.parse_for_destructure(start);
        }

        // `for ({field, field} in collection)` — shape destructuring form.
        if matches!(self.peek(), Token::LBrace) {
            return self.parse_for_shape_destructure(start);
        }

        // Catch `for ([a, b] in ...)` — array destructuring is not supported in for loops.
        // Yinz has no tuple types; the user likely wants a shape with named fields.
        if matches!(self.peek(), Token::LBracket) {
            let bracket_span = self.current_span();
            self.diags.push(Diagnostic::error(
                bracket_span,
                "Array destructuring `[a, b]` isn't supported in `for` loop headers.",
                "Loop with a single binding and access fields directly:\n  for (config in intervals) {\n      config.minutes\n      config.timeframe\n  }",
                "Array indices aren't compile-time verified — `[a, b]` could silently miss elements after a refactor. Named shape fields are statically guaranteed. The shape iterator compiles to the same pointer-arithmetic loop a tuple array would.",
            ));
            // Recover: skip to `{` so the body parses cleanly.
            while !matches!(self.peek(), Token::LBrace | Token::Eof) {
                self.advance();
            }
            let body = if matches!(self.peek(), Token::LBrace) {
                self.advance(); // consume `{`
                self.parse_block()
            } else {
                let span = SourceSpan::new(self.file, start, self.current_span().end);
                Block {
                    stmts: vec![],
                    span,
                }
            };
            let span = SourceSpan::new(self.file, start, body.span.end);
            return Stmt::For {
                var: "_".to_string(),
                var_span: span.clone(),
                iter: Expr::Error(span.clone()),
                body,
                span,
                destructure_pattern: None,
                map_destructure_pattern: None,
            };
        }

        let (var, var_span) = match self.peek().clone() {
            Token::Identifier(n) => {
                let span = self.current_span();
                self.advance();
                (n, span)
            }
            _ => {
                let span = self.current_span();
                self.diags.push(Diagnostic::error(
                    span.clone(),
                    "Expected a loop variable name after `for (`.",
                    "Write `for (i in range(0, 10)) { ... }` with a variable name before `in`.",
                    "The loop variable holds the current item on each iteration.",
                ));
                ("_".to_string(), span)
            }
        };

        if self.expect(&Token::In).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                format!("Expected `in` after loop variable `{var}`."),
                format!("Write `for ({var} in collection) {{ ... }}`"),
                "The `in` keyword separates the loop variable from the collection being iterated.",
            ));
        }

        let iter = self.parse_expr(0);

        if self.expect(&Token::RParen).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `)` to close the `for` loop header.",
                "Write `for (x in collection) { ... }` — close the parentheses before the `{`.",
                "Every `(` in a `for` header must be matched with a `)`.",
            ));
        }

        if self.expect(&Token::LBrace).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `{` to open the `for` body.",
                "Write `for (x in collection) { ... }` with curly braces around the body.",
                "Curly braces are always required in Yinz.",
            ));
            let span = SourceSpan::new(self.file, start, self.current_span().end);
            return Stmt::For {
                var,
                var_span,
                iter,
                body: Block {
                    stmts: vec![],
                    span: span.clone(),
                },
                span,
                destructure_pattern: None,
                map_destructure_pattern: None,
            };
        }

        let body = self.parse_block();
        let end = body.span.end;
        Stmt::For {
            var,
            var_span,
            iter,
            body,
            span: SourceSpan::new(self.file, start, end),
            destructure_pattern: None,
            map_destructure_pattern: None,
        }
    }

    /// Parse `for ({field, field as name, ...} in collection) { body }` — shape destructuring.
    ///
    /// Desugars to:
    ///   `for (__shape in collection) { let field = __shape.field; ... body ... }`
    ///
    /// Supports optional `as` rename: `{ minutes as mins }` binds `__shape.minutes` to `mins`.
    fn parse_for_shape_destructure(&mut self, start: usize) -> Stmt {
        self.advance(); // consume `{`

        // Parse comma-separated field bindings: `field` or `field as name`.
        struct FieldBinding {
            field: String,
            var: String,
            span: SourceSpan,
        }
        let mut fields: Vec<FieldBinding> = Vec::new();

        loop {
            match self.peek() {
                Token::RBrace | Token::Eof => break,
                Token::Comma => {
                    self.advance();
                }
                Token::Identifier(_) => {
                    let field_span = self.current_span();
                    let field_name = if let Token::Identifier(n) = self.peek().clone() {
                        self.advance();
                        n
                    } else {
                        unreachable!()
                    };

                    let var_name = if matches!(self.peek(), Token::Identifier(n) if n == "as") {
                        self.advance(); // consume `as`
                        match self.peek().clone() {
                            Token::Identifier(n) => {
                                self.advance();
                                n
                            }
                            _ => {
                                self.diags.push(Diagnostic::error(
                                    self.current_span(),
                                    "Expected a variable name after `as` in shape destructure.",
                                    format!("Write `{{ {field_name} as myName }}` to rename the binding."),
                                    "The `as` keyword renames the field to a different local variable name.",
                                ));
                                field_name.clone()
                            }
                        }
                    } else {
                        field_name.clone()
                    };

                    fields.push(FieldBinding {
                        field: field_name,
                        var: var_name,
                        span: field_span,
                    });
                }
                _ => {
                    self.diags.push(Diagnostic::error(
                        self.current_span(),
                        "Expected a field name in shape destructure.",
                        "Write `for ({ field1, field2 } in collection) { ... }` with field names from the shape.",
                        "Shape destructuring lists the fields you want to bind as local variables.",
                    ));
                    self.advance();
                }
            }
        }

        if self.expect(&Token::RBrace).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `}` to close the shape destructure pattern.",
                "Write `for ({ field1, field2 } in collection) { ... }` — close with `}`.",
                "Every `{` in a destructure pattern must be matched with a `}`.",
            ));
        }

        if self.expect(&Token::In).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `in` after `{ ... }` in shape for-loop.",
                "Write `for ({ field } in collection) { ... }` — put the collection after `in`.",
                "The `in` keyword separates the destructure pattern from the collection.",
            ));
        }

        let iter = self.parse_expr(0);

        if self.expect(&Token::RParen).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `)` to close the `for` loop header.",
                "Write `for ({ field } in collection) { ... }` — close the outer `(` with `)`.",
                "Every `(` in a `for` header must be matched with a `)`.",
            ));
        }

        if self.expect(&Token::LBrace).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `{` to open the `for` body.",
                "Write `for ({ field } in collection) { ... }` with curly braces around the body.",
                "Curly braces are always required in Yinz.",
            ));
            let span = SourceSpan::new(self.file, start, self.current_span().end);
            return Stmt::For {
                var: "__shape".to_string(),
                var_span: span.clone(),
                iter,
                body: Block {
                    stmts: vec![],
                    span: span.clone(),
                },
                span,
                destructure_pattern: None,
                map_destructure_pattern: None,
            };
        }

        let user_body = self.parse_block();
        let body_end = user_body.span.end;
        let body_span = user_body.span.clone();
        let item_span = body_span.clone();

        // Build the formatter's surface representation before desugaring.
        let destructure_pattern: Vec<ForDestructureBinding> = fields
            .iter()
            .map(|f| ForDestructureBinding {
                field: f.field.clone(),
                alias: if f.var != f.field {
                    Some(f.var.clone())
                } else {
                    None
                },
            })
            .collect();

        // Desugar: prepend `let field = __shape.field` for each binding.
        let mut desugared_stmts: Vec<Stmt> = fields
            .iter()
            .map(|f| Stmt::Let {
                is_const: false,
                name: f.var.clone(),
                name_span: f.span.clone(),
                ty: None,
                value: Expr::FieldAccess {
                    receiver: Box::new(Expr::Ident("__shape".to_string(), item_span.clone())),
                    field: f.field.clone(),
                    field_span: f.span.clone(),
                    span: f.span.clone(),
                },
                span: f.span.clone(),
            })
            .collect();
        desugared_stmts.extend(user_body.stmts);

        let full_span = SourceSpan::new(self.file, start, body_end);
        Stmt::For {
            var: "__shape".to_string(),
            var_span: item_span,
            iter,
            body: Block {
                stmts: desugared_stmts,
                span: body_span,
            },
            span: full_span,
            destructure_pattern: Some(destructure_pattern),
            map_destructure_pattern: None,
        }
    }

    /// Parse the `for ((k, v) in m) { body }` tuple-destructure form.
    ///
    /// Called after `for (` has been consumed and `(` is the current token (the
    /// inner pair). Desugars to:
    ///   `for (entry in m) { let k = entry.key; let v = entry.value; [body] }`
    ///
    /// The synthetic `entry` binding is exposed to the user's body stmts; k and v
    /// are introduced as `let` bindings at the top of the desugared body.
    fn parse_for_destructure(&mut self, start: usize) -> Stmt {
        self.advance(); // consume inner `(`

        // Parse `k`
        let (key_name, key_span) = match self.peek().clone() {
            Token::Identifier(n) => {
                let s = self.current_span();
                self.advance();
                (n, s)
            }
            _ => {
                let s = self.current_span();
                self.diags.push(Diagnostic::error(
                    s.clone(),
                    "Expected the key variable name in `for ((k, v) in m)`.",
                    "Write `for ((key, value) in m)` with two names separated by `,`.",
                    "The first name receives the map key on each iteration.",
                ));
                ("_k".to_string(), s)
            }
        };

        if self.expect(&Token::Comma).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `,` between names in `for ((k, v) in m)`.",
                "Write `for ((key, value) in m)` — separate the two variable names with a comma.",
                "The tuple-destructure form needs exactly two variable names.",
            ));
        }

        // Parse `v`
        let (val_name, val_span) = match self.peek().clone() {
            Token::Identifier(n) => {
                let s = self.current_span();
                self.advance();
                (n, s)
            }
            _ => {
                let s = self.current_span();
                self.diags.push(Diagnostic::error(
                    s.clone(),
                    "Expected the value variable name in `for ((k, v) in m)`.",
                    "Write `for ((key, value) in m)` with two names separated by `,`.",
                    "The second name receives the map value on each iteration.",
                ));
                ("_v".to_string(), s)
            }
        };

        if self.expect(&Token::RParen).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `)` to close the destructure pair in `for ((k, v) in m)`.",
                "Write `for ((key, value) in m)` — close the inner `(` with `)`.",
                "The inner pair needs a closing `)`.",
            ));
        }

        if self.expect(&Token::In).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `in` after `(k, v)` in map for-loop.",
                "Write `for ((key, value) in m)` — put the collection after `in`.",
                "The `in` keyword separates the destructure pattern from the collection.",
            ));
        }

        let iter = self.parse_expr(0);

        if self.expect(&Token::RParen).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `)` to close the `for` loop header.",
                "Write `for ((k, v) in m) { ... }` — close the outer `(` with `)`.",
                "Every `(` in a `for` header must be matched with a `)`.",
            ));
        }

        if self.expect(&Token::LBrace).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected `{` to open the `for` body.",
                "Write `for ((k, v) in m) { ... }` with curly braces around the body.",
                "Curly braces are always required in Yinz.",
            ));
            let span = SourceSpan::new(self.file, start, self.current_span().end);
            // Synthetic entry binding for error recovery
            let entry_span = key_span.clone();
            return Stmt::For {
                var: "__entry".to_string(),
                var_span: entry_span.clone(),
                iter,
                body: Block {
                    stmts: vec![],
                    span: span.clone(),
                },
                span,
                destructure_pattern: None,
                map_destructure_pattern: None,
            };
        }

        let user_body = self.parse_block();
        let body_end = user_body.span.end;
        let body_span = user_body.span.clone();

        // Desugar: inject `let k = __entry.key` and `let v = __entry.value` at the
        // top of the body, then append the user's statements.
        //
        // WHY each node gets its own span: typeck records every expression's type under
        // its `(start, end)` span and codegen reads it back by the same key
        // (`expr_types`). The three expressions synthesized here — the `.key` access
        // (type K), the `.value` access (type V) and the `__entry` receivers (type
        // MapEntry<K, V>) — must therefore not share a span, or the last type recorded
        // overwrites the others and codegen sees `__entry` as a `K`/`V` ("field_gep:
        // receiver is not a Shape"). The accesses reuse the span of the name they bind;
        // both receivers share the body span (same MapEntry type, and a block is never an
        // expression, so no user expression can collide with it — same approach as
        // `parse_for_shape_destructure`).
        let entry_span = key_span.clone();
        let entry_receiver_span = body_span.clone();
        let key_binding = Stmt::Let {
            is_const: false,
            name: key_name.clone(),
            name_span: key_span.clone(),
            ty: None,
            value: Expr::FieldAccess {
                receiver: Box::new(Expr::Ident(
                    "__entry".to_string(),
                    entry_receiver_span.clone(),
                )),
                field: "key".to_string(),
                field_span: key_span.clone(),
                span: key_span.clone(),
            },
            span: key_span.clone(),
        };
        let val_binding = Stmt::Let {
            is_const: false,
            name: val_name.clone(),
            name_span: val_span.clone(),
            ty: None,
            value: Expr::FieldAccess {
                receiver: Box::new(Expr::Ident(
                    "__entry".to_string(),
                    entry_receiver_span.clone(),
                )),
                field: "value".to_string(),
                field_span: val_span.clone(),
                span: val_span.clone(),
            },
            span: val_span.clone(),
        };

        let mut desugared_stmts = vec![key_binding, val_binding];
        desugared_stmts.extend(user_body.stmts);

        let full_span = SourceSpan::new(self.file, start, body_end);
        Stmt::For {
            var: "__entry".to_string(),
            var_span: entry_span,
            iter,
            body: Block {
                stmts: desugared_stmts,
                span: body_span,
            },
            span: full_span,
            destructure_pattern: None,
            map_destructure_pattern: Some((key_name, val_name)),
        }
    }

    fn parse_return(&mut self) -> Stmt {
        let start = self.current_span().start;
        self.advance(); // consume `return`

        // `return` alone (nothing follows that's an expression start) → return None
        let value = if self.is_stmt_boundary() || matches!(self.peek(), Token::Eof) {
            None
        } else {
            Some(self.parse_expr(0))
        };

        let end = value.as_ref().map(|e| e.span().end).unwrap_or(start + 6); // len("return")
        Stmt::Return {
            value,
            span: SourceSpan::new(self.file, start, end),
        }
    }

    /// Parse an expression with the given minimum binding power.
    ///
    /// Binding powers follow the operator precedence table in `spec/operators.md`:
    ///   `or`=2  `and`=4  `|`=6  `^`=8  `&`=10  `==`/`!=`=12
    ///   `<`/`>`/`<=`/`>=`=14  `<<`/`>>`=16  `+`/`-`=18  `*`/`/`/`%`=20
    ///
    /// Call (postfix `(`) and method-call (postfix `.`) have the highest
    /// effective priority: they are consumed greedily before any infix check.
    ///
    /// Unary prefix operators (`-`, `~`) use right-BP=21 (higher than `*`/`/`).
    pub fn parse_expr(&mut self, min_bp: u8) -> Expr {
        if self.expr_depth >= 256 {
            let span = self.current_span();
            // Emit the diagnostic only once to avoid a cascade.
            let already_reported = self
                .diags
                .iter()
                .any(|d| d.what.starts_with("Expression nesting too deep"));
            if !already_reported {
                self.diags.push(Diagnostic::error(
                    span.clone(),
                    "Expression nesting too deep (max 256 levels).",
                    "Break this expression into smaller pieces with named `let` bindings — Yinz prefers step-by-step over chains anyway (Golden Rule 9).",
                    "The parser uses one stack frame per nested expression. At 256 levels we're well past any reasonable code; further nesting would crash the compiler. The limit catches both typos (a million open parens) and adversarial inputs.",
                ));
                // Drain tokens to the next statement boundary so recovery doesn't loop.
                self.recover_to_rbrace();
            }
            return Expr::Error(span);
        }
        self.expr_depth += 1;
        let mut lhs = self.parse_prefix(min_bp);

        loop {
            // Postfix (highest precedence): call `(`, method `.`, index `[`, generic call `<`
            match self.peek() {
                Token::LParen => {
                    lhs = self.parse_call(lhs, None);
                    continue;
                }
                Token::Dot => {
                    lhs = self.parse_dot_postfix(lhs);
                    continue;
                }
                Token::LBracket => {
                    lhs = self.parse_index_access(lhs);
                    continue;
                }
                Token::Lt => {
                    // Speculatively try `<TypeArgs>(` for a generic call.
                    // If backtrack succeeds without `(` following, fall through
                    // to the infix handler which treats `<` as comparison.
                    if let Some(type_args) = self.try_parse_type_args() {
                        lhs = self.parse_call(lhs, Some(type_args));
                        continue;
                    }
                }
                _ => {}
            }

            if matches!(self.peek(), Token::Is) && !self.peek_is_arm_pattern() {
                if IS_CHECK_BP <= min_bp {
                    break;
                }
                lhs = self.parse_is_check(lhs);
                continue;
            }

            // Binary infix
            let Some((lbp, rbp)) = infix_bp(self.peek()) else {
                break;
            };
            if lbp <= min_bp {
                break;
            }
            let op_span = self.current_span();
            let op = self.consume_bin_op();
            let rhs = self.parse_expr(rbp);
            let span = SourceSpan::new(self.file, lhs.span().start, rhs.span().end);
            let _ = op_span;
            lhs = Expr::BinOp {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                span,
            };
        }

        self.expr_depth -= 1;
        lhs
    }

    fn peek_is_arm_pattern(&self) -> bool {
        if !matches!(self.peek(), Token::Is) || !matches!(self.peek_ahead(1), Token::Identifier(_))
        {
            return false;
        }
        let mut after_names = 2;
        while *self.peek_ahead(after_names) == Token::Or
            && names_a_listed_type(
                self.peek_ahead(after_names + 1),
                self.peek_ahead(after_names + 2),
            )
        {
            after_names += 2;
        }
        *self.peek_ahead(after_names) == Token::FatArrow
    }

    fn parse_is_check(&mut self, lhs: Expr) -> Expr {
        let is_start = lhs.span().start;
        self.advance(); // consume `is`
        let ty_span = self.current_span();
        let ty_name = if let Token::Identifier(name) = self.peek().clone() {
            self.record_type_name(&ty_span);
            self.advance();
            name
        } else {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Expected a type name after `is`.",
                "Write `if (x is Circle)` where `Circle` is a union variant type.",
                "`is` checks which variant of a union type a value is at runtime.",
            ));
            String::new()
        };
        let mut is_end = if ty_name.is_empty() {
            ty_span.start
        } else {
            ty_span.end
        };
        let mut types = vec![TypePath {
            name: ty_name,
            span: ty_span,
        }];
        if !types[0].name.is_empty() {
            self.continue_is_type_list(&mut types, &mut is_end);
        }
        Expr::Is {
            expr: Box::new(lhs),
            types,
            span: SourceSpan::new(self.file, is_start, is_end),
        }
    }

    fn continue_is_type_list(&mut self, types: &mut Vec<TypePath>, is_end: &mut usize) {
        let mut first_pipe: Option<SourceSpan> = None;
        while matches!(self.peek(), Token::Or | Token::Pipe)
            && names_a_listed_type(self.peek_ahead(1), self.peek_ahead(2))
        {
            self.advance_past_union_joiner(&mut first_pipe);
            let name_span = self.current_span();
            let Token::Identifier(name) = self.peek().clone() else {
                break;
            };
            self.record_type_name(&name_span);
            self.advance();
            *is_end = name_span.end;
            types.push(TypePath {
                name,
                span: name_span,
            });
        }
        if let Some(pipe_span) = first_pipe {
            let union_with_or =
                ynz_ast::join_union_variants(types.iter().map(|listed| listed.name.as_str()));
            self.diags.push(pipe_union_error(pipe_span, &union_with_or));
        }
    }

    fn parse_prefix(&mut self, min_bp: u8) -> Expr {
        match self.peek() {
            Token::Minus => {
                let span = self.current_span();
                self.advance();
                let operand = self.parse_expr(21); // right-BP for unary (above *)
                let end = operand.span().end;
                Expr::UnaryOp {
                    op: UnaryOpKind::Neg,
                    operand: Box::new(operand),
                    span: SourceSpan::new(self.file, span.start, end),
                }
            }
            Token::Not => {
                let span = self.current_span();
                if min_bp > NOT_OPERAND_MAX_CONTEXT_BP {
                    self.diags.push(Diagnostic::error(
                        span.clone(),
                        "`not` needs parentheses here.",
                        "Put the `not` part in parentheses: `x == (not y)`.",
                        "`not` covers everything to its right, so without parentheses it would also cover the rest of the comparison, and the line would not mean what it reads like.",
                    ));
                }
                self.advance();
                let operand = self.parse_expr(NOT_OPERAND_BP);
                let end = operand.span().end;
                Expr::UnaryOp {
                    op: UnaryOpKind::Not,
                    operand: Box::new(operand),
                    span: SourceSpan::new(self.file, span.start, end),
                }
            }
            Token::Tilde => {
                let span = self.current_span();
                self.advance();
                let operand = self.parse_expr(21);
                let end = operand.span().end;
                Expr::UnaryOp {
                    op: UnaryOpKind::BitNot,
                    operand: Box::new(operand),
                    span: SourceSpan::new(self.file, span.start, end),
                }
            }
            _ => self.parse_atom(),
        }
    }

    fn parse_atom(&mut self) -> Expr {
        match self.peek().clone() {
            Token::None => {
                let span = self.current_span();
                self.advance();
                Expr::NoneLit { span }
            }
            Token::IntLit(n) => {
                let span = self.current_span();
                self.advance();
                Expr::IntLit(n, span)
            }
            Token::NumberLit(s) => {
                let span = self.current_span();
                self.advance();
                Expr::NumberLit(s, span)
            }
            Token::True => {
                let span = self.current_span();
                self.advance();
                Expr::BoolLit(true, span)
            }
            Token::False => {
                let span = self.current_span();
                self.advance();
                Expr::BoolLit(false, span)
            }
            Token::StringLit(bytes) => {
                let span = self.current_span();
                self.advance();
                Expr::StringLit(bytes, span)
            }
            // M7 P1: backtick string literal — may contain ${...} interpolations.
            Token::BacktickString(_) => self.parse_backtick_string(),
            Token::Identifier(name) => {
                let span = self.current_span();
                self.advance();
                // Prefix-form struct literal `Player { ... }` — banned; teaching diagnostic.
                if matches!(self.peek(), Token::LBrace) && self.peek_is_struct_lit_start(0) {
                    let brace_span = self.current_span();
                    self.diags.push(Diagnostic::error(
                        brace_span,
                        format!("`{name} {{ ... }}` is not valid Yinz shape value syntax."),
                        format!("Use an annotation-driven literal: `let p: {name} = {{ ... }}`"),
                        "In Yinz, shape values are written without a type prefix — the type comes from the `let`/`const` annotation.",
                    ));
                    // Parse and discard the body so the parser recovers cleanly.
                    self.advance(); // consume `{`
                    let _ = self.parse_struct_lit_fields();
                    return Expr::Error(span);
                }
                Expr::Ident(name, span)
            }
            Token::SelfValue => {
                let span = self.current_span();
                self.advance();
                Expr::SelfValue { span }
            }
            Token::LBrace if self.peek_is_map_lit_start() => self.parse_map_lit(),
            Token::LBrace if self.peek_is_struct_lit_start(0) => self.parse_struct_lit(),
            // Empty `{}` — parse as a struct literal with no fields; typeck resolves
            // based on the annotation (empty shape literal vs empty map literal).
            Token::LBrace if matches!(self.peek_ahead(1), Token::RBrace) => self.parse_struct_lit(),
            Token::LBrace if matches!(self.peek_ahead(1), Token::LBrace) => {
                self.parse_doubled_open_brace()
            }
            Token::LParen => {
                self.advance(); // consume `(`
                let inner = self.parse_expr(0);
                if self.expect(&Token::RParen).is_none() {
                    self.diags.push(Diagnostic::error(
                        self.current_span(),
                        "Missing `)` to close this expression.",
                        "Add `)` after the expression.",
                        "Every `(` must be matched with a `)`.",
                    ));
                }
                inner
            }
            Token::LBracket => self.parse_array_lit(),
            // M8 P5: `wait expr` and `background expr` concurrency keywords.
            Token::Wait => {
                let start = self.current_span().start;
                self.advance(); // consume `wait`
                let inner = self.parse_expr(0);
                let span = SourceSpan::new(self.file, start, inner.span().end);
                Expr::Wait(Box::new(inner), span)
            }
            Token::Background => {
                let start = self.current_span().start;
                self.advance(); // consume `background`
                let inner = self.parse_expr(0);
                let span = SourceSpan::new(self.file, start, inner.span().end);
                Expr::Background(Box::new(inner), span)
            }
            // M8 P4: `sensitive(expr)` — constructor form.
            // `sensitive` is a keyword token in type position; in expression position
            // it looks like a function call: `sensitive(`value`)`.
            Token::Sensitive => {
                let start = self.current_span().start;
                self.advance(); // consume `sensitive`
                                // Parse as a function-call-like form.
                let callee_span = SourceSpan::new(self.file, start, self.current_span().start);
                let callee = Expr::Ident("sensitive".to_string(), callee_span);
                if matches!(self.peek(), Token::LParen) {
                    self.advance(); // consume `(`
                    let arg = self.parse_expr(0);
                    let end = self.current_span().end;
                    let _ = self.expect(&Token::RParen);
                    Expr::Call(Box::new(CallExpr {
                        callee,
                        type_args: None,
                        args: vec![arg],
                        span: SourceSpan::new(self.file, start, end),
                    }))
                } else {
                    self.diags.push(Diagnostic::error(
                        self.current_span(),
                        "Expected `(` after `sensitive`.",
                        "Write `sensitive(`my secret`)`.",
                        "`sensitive` marks a string value as sensitive so it auto-redacts in print output.",
                    ));
                    Expr::Error(SourceSpan::new(self.file, start, self.current_span().end))
                }
            }
            _ => {
                let span = self.current_span();
                if self.is_stmt_boundary() {
                    // Don't consume — let the block/statement parser handle the boundary.
                    self.diags.push(Diagnostic::error(
                        span.clone(),
                        format!(
                            "Expected a value here, but found `{}`.",
                            token_display(self.peek())
                        ),
                        "Write a value, variable name, or expression.",
                        "Expressions need something to evaluate — a number, name, or calculation.",
                    ));
                } else {
                    self.diags.push(Diagnostic::error(
                        span.clone(),
                        format!("`{}` cannot appear here.", token_display(self.peek())),
                        "Write a value or expression instead.",
                        "Expressions need something to evaluate — a number, name, or calculation.",
                    ));
                    self.advance();
                }
                Expr::Error(span)
            }
        }
    }

    /// Parse a backtick-quoted string literal into `Expr::InterpolatedString`.
    ///
    /// Called when the current token is `BacktickString(...)`. Collects all
    /// consecutive literal segments and `${...}` interpolations until the string
    /// is complete (no more `BacktickString` / `InterpolationStart` follow).
    ///
    /// The token stream for `` `hello ${name}!` `` looks like:
    ///   BacktickString("hello ") · InterpolationStart · Identifier("name") · InterpolationEnd · BacktickString("!")
    fn parse_backtick_string(&mut self) -> Expr {
        use ynz_ast::nodes::StringPart;

        let start_span = self.current_span();
        let mut parts: Vec<StringPart> = Vec::new();

        loop {
            match self.peek().clone() {
                Token::BacktickString(bytes) => {
                    let seg_span = self.current_span();
                    self.advance();
                    parts.push(StringPart::Lit(bytes, seg_span));
                    // After a Lit segment the string is either done or continues with
                    // another BacktickString (adjacent segments — shouldn't happen from
                    // the lexer, but handle defensively) or we're done.
                    // The next token is NOT BacktickString or InterpolationStart → done.
                    if !matches!(
                        self.peek(),
                        Token::BacktickString(_) | Token::InterpolationStart
                    ) {
                        break;
                    }
                }
                Token::InterpolationStart => {
                    let _start = self.current_span();
                    self.advance(); // consume `${`
                    let expr_span_start = self.current_span();
                    let inner = self.parse_expr(0);
                    // The lexer emits InterpolationEnd when it sees the matching `}`.
                    // Consume it here.
                    let expr_span_end = self.current_span();
                    if !matches!(self.peek(), Token::InterpolationEnd) {
                        self.diags.push(Diagnostic::error(
                            expr_span_end.clone(),
                            "Missing `}` to close this string interpolation.",
                            "Add `}` after the expression: `` `Hello ${name}` ``",
                            "Every `${` inside a backtick string must be closed with `}`.",
                        ));
                    } else {
                        self.advance(); // consume `}`
                    }
                    let span = SourceSpan::new(
                        &expr_span_start.file,
                        expr_span_start.start,
                        self.current_span().start,
                    );
                    parts.push(StringPart::Expr(Box::new(inner), span));
                    // After InterpolationEnd the lexer emits the next BacktickString.
                }
                _ => break,
            }
        }

        let end_span = if parts.is_empty() {
            start_span.clone()
        } else {
            self.current_span()
        };
        let full_span = SourceSpan::new(
            &start_span.file,
            start_span.start,
            end_span.start.max(start_span.end),
        );
        Expr::InterpolatedString(parts, full_span)
    }

    fn parse_call(&mut self, callee: Expr, type_args: Option<Vec<Type>>) -> Expr {
        if let (Expr::Ident(_, callee_span), Some(positions)) = (&callee, &mut self.type_positions)
        {
            positions.call_callees.push(callee_span.clone());
        }
        let start = callee.span().start;
        self.advance(); // consume `(`

        let mut args = Vec::new();
        // Defense-in-depth: same forward-progress guarantee as parse_block.
        // The real fix is the pos_before check in the _ => arm below.
        let mut call_budget = 10_000usize;
        loop {
            debug_assert!(
                { call_budget = call_budget.saturating_sub(1); call_budget > 0 },
                "parse_call: iteration budget exhausted — missing forward-progress guarantee (file bug, not user bug)"
            );
            match self.peek() {
                Token::RParen => {
                    let end = self.current_span();
                    self.advance();
                    return Expr::Call(Box::new(CallExpr {
                        callee,
                        type_args,
                        args,
                        span: SourceSpan::new(self.file, start, end.end),
                    }));
                }
                Token::RBrace | Token::Eof => {
                    self.diags.push(Diagnostic::error(
                        self.current_span(),
                        "Missing `)` to close the argument list.",
                        "Add `)` after the last argument.",
                        "Every `(` in a function call must be matched with a `)`.",
                    ));
                    let end = self.current_span().end;
                    return Expr::Call(Box::new(CallExpr {
                        callee,
                        type_args,
                        args,
                        span: SourceSpan::new(self.file, start, end),
                    }));
                }
                Token::Comma => {
                    self.advance(); // consume `,` between args
                }
                _ => {
                    let pos_before = self.pos;
                    args.push(self.parse_expr(0));
                    // Forward-progress guarantee: if parse_expr(0) returned without
                    // consuming any token (e.g., parse_atom saw a stmt-boundary token
                    // and declined to consume it), advance to avoid looping forever.
                    if self.pos == pos_before {
                        self.advance();
                    }
                }
            }
        }
    }

    /// Parse `receiver[index]` into `Expr::IndexAccess`.
    fn parse_index_access(&mut self, receiver: Expr) -> Expr {
        let start = receiver.span().start;
        self.advance(); // consume `[`

        let index = self.parse_expr(0);

        if self.expect(&Token::RBracket).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Missing `]` to close the index expression.",
                "Write `value[index]` — close the bracket after the index.",
                "Every `[` in an index expression must be matched with a `]`.",
            ));
        }

        let end = self
            .tokens
            .get(self.pos.saturating_sub(1))
            .map(|s| s.span.end)
            .unwrap_or(start);
        Expr::IndexAccess {
            receiver: Box::new(receiver),
            index: Box::new(index),
            span: SourceSpan::new(self.file, start, end),
        }
    }

    /// Parse `[expr, expr, ...]` into `Expr::ArrayLit`.
    fn parse_array_lit(&mut self) -> Expr {
        let start = self.current_span().start;
        self.advance(); // consume `[`
        let mut elements = Vec::new();

        // Empty array.
        if matches!(self.peek(), Token::RBracket) {
            let end = self.current_span().end;
            self.advance();
            return Expr::ArrayLit {
                elements,
                span: SourceSpan::new(self.file, start, end),
            };
        }

        // First element — no leading comma required.
        if matches!(self.peek(), Token::Eof) {
            self.diags.push(Diagnostic::error(
                self.eof_span(),
                "Missing `]` to close this array literal.",
                "Add `]` after the last element.",
                "Every `[` in an array literal must be matched with a `]`.",
            ));
            return Expr::ArrayLit {
                elements,
                span: SourceSpan::new(self.file, start, self.current_span().end),
            };
        }
        elements.push(self.parse_expr(0));

        // Subsequent elements — comma required, trailing comma allowed.
        loop {
            match self.peek() {
                Token::RBracket => {
                    let end = self.current_span().end;
                    self.advance();
                    return Expr::ArrayLit {
                        elements,
                        span: SourceSpan::new(self.file, start, end),
                    };
                }
                Token::Eof => {
                    self.diags.push(Diagnostic::error(
                        self.eof_span(),
                        "Missing `]` to close this array literal.",
                        "Add `]` after the last element.",
                        "Every `[` in an array literal must be matched with a `]`.",
                    ));
                    break;
                }
                Token::Comma => {
                    self.advance(); // consume `,`
                                    // Trailing comma — next token closes the array.
                    if matches!(self.peek(), Token::RBracket) {
                        let end = self.current_span().end;
                        self.advance();
                        return Expr::ArrayLit {
                            elements,
                            span: SourceSpan::new(self.file, start, end),
                        };
                    }
                    if matches!(self.peek(), Token::Eof) {
                        self.diags.push(Diagnostic::error(
                            self.eof_span(),
                            "Missing `]` to close this array literal.",
                            "Add `]` after the last element.",
                            "Every `[` in an array literal must be matched with a `]`.",
                        ));
                        break;
                    }
                    elements.push(self.parse_expr(0));
                }
                _ => {
                    // Missing comma between elements.
                    let span = self.current_span();
                    self.diags.push(Diagnostic::error(
                        span,
                        "Expected `,` between array elements.",
                        "Add a comma after the previous element: `[a, b, c]`",
                        "Array elements must be separated by commas. A trailing comma after the last element is also fine: `[a, b, c,]`",
                    ));
                    // Recover by parsing this as the next element anyway. An element that
                    // consumed no token would repeat forever (`[{{ a: 1 }}]`), so stop there.
                    let position_before_element = self.pos;
                    elements.push(self.parse_expr(0));
                    if self.pos == position_before_element && !self.pending_gt {
                        break;
                    }
                }
            }
        }
        let end = self
            .tokens
            .get(self.pos.saturating_sub(1))
            .map(|s| s.span.end)
            .unwrap_or(start);
        Expr::ArrayLit {
            elements,
            span: SourceSpan::new(self.file, start, end),
        }
    }

    /// Undo the type names recorded since a speculative parse started.
    fn forget_type_names_after(&mut self, saved_count: Option<usize>) {
        if let (Some(positions), Some(count)) = (&mut self.type_positions, saved_count) {
            positions.type_names.truncate(count);
        }
    }

    /// Speculatively parse a generic type-argument list `<T, U>` followed by `(`.
    ///
    /// Returns `Some(type_args)` and leaves the parser positioned at `(` if the
    /// sequence `< type [, type]* > (` is found within 32 tokens.
    /// Returns `None` and restores parser state (position + diagnostics) on any
    /// failure — the `<` is treated as a comparison operator by the caller.
    fn try_parse_type_args(&mut self) -> Option<Vec<Type>> {
        debug_assert!(matches!(self.peek(), Token::Lt));

        let saved_pos = self.pos;
        let saved_diags_len = self.diags.len();
        let saved_type_name_count = self.type_positions.as_ref().map(|p| p.type_names.len());

        self.advance(); // consume `<`
        let mut tokens_consumed: usize = 1;
        let mut args = Vec::new();

        loop {
            tokens_consumed += 1;
            if tokens_consumed > 32 {
                self.pos = saved_pos;
                self.diags.truncate(saved_diags_len);
                self.forget_type_names_after(saved_type_name_count);
                return None;
            }

            match self.peek() {
                Token::Gt => {
                    self.advance();
                    break;
                }
                Token::Comma => {
                    self.advance();
                }
                Token::Eof | Token::RBrace | Token::RParen => {
                    self.pos = saved_pos;
                    self.diags.truncate(saved_diags_len);
                    self.forget_type_names_after(saved_type_name_count);
                    return None;
                }
                _ => {
                    let pre = self.pos;
                    let ty = self.parse_type_with_depth(0);
                    let used = self.pos.saturating_sub(pre);
                    tokens_consumed += used;
                    if matches!(ty, Type::Error) {
                        self.pos = saved_pos;
                        self.diags.truncate(saved_diags_len);
                        self.forget_type_names_after(saved_type_name_count);
                        return None;
                    }
                    args.push(ty);
                }
            }
        }

        // Succeed only when `(` immediately follows — this is a generic call.
        if !matches!(self.peek(), Token::LParen) {
            self.pos = saved_pos;
            self.diags.truncate(saved_diags_len);
            self.forget_type_names_after(saved_type_name_count);
            return None;
        }

        Some(args)
    }

    /// Parse a `<T>` type-parameter list in a generic function or shape declaration.
    ///
    /// Called when the parser is positioned immediately after the declaration name.
    /// Returns an empty Vec when `<` is not present (non-generic declaration).
    fn parse_generic_params(&mut self) -> Vec<GenericParam> {
        if !matches!(self.peek(), Token::Lt) {
            return Vec::new();
        }
        self.advance(); // consume `<`

        let mut params = Vec::new();

        loop {
            match self.peek() {
                // Natural list terminators and hard boundaries — stop collecting params.
                Token::Gt | Token::Eof | Token::LBrace | Token::LParen | Token::Arrow => break,
                Token::Comma => {
                    self.advance();
                    continue;
                }
                _ => {}
            }

            let param_start = self.current_span().start;
            let (name, name_span) = match self.peek().clone() {
                Token::Identifier(n) => {
                    let span = self.current_span();
                    self.advance();
                    (n, span)
                }
                _ => {
                    self.diags.push(Diagnostic::error(
                        self.current_span(),
                        "Expected a type parameter name here.",
                        "Write `<T>` or `<T follows Comparable>` for the type parameter list.",
                        "Type parameters are names — usually a short uppercase letter like `T`, `U`, or `Key`.",
                    ));
                    // Consume to a safe boundary; stop at hard delimiters so we don't loop.
                    while !matches!(
                        self.peek(),
                        Token::Gt
                            | Token::Comma
                            | Token::Eof
                            | Token::LBrace
                            | Token::LParen
                            | Token::Arrow
                    ) {
                        self.advance();
                    }
                    if matches!(self.peek(), Token::Comma) {
                        self.advance(); // skip comma to try the next param
                    }
                    continue;
                }
            };

            // Optional `follows Contract` — one contract per type parameter.
            let mut constraints = Vec::new();
            if matches!(self.peek(), Token::Follows) {
                self.advance(); // consume `follows`
                match self.peek().clone() {
                    Token::Identifier(contract) => {
                        let cspan = self.current_span();
                        self.advance();
                        constraints.push((contract, cspan));
                    }
                    _ => {
                        self.diags.push(Diagnostic::error(
                            self.current_span(),
                            "Expected a contract name after `follows` in the type parameter list.",
                            "Write `<T follows Comparable>` where `Comparable` is a shape with contract signatures.",
                            "The `follows` constraint restricts which concrete types can fill in the type parameter.",
                        ));
                    }
                }
            }

            let end = self
                .tokens
                .get(self.pos.saturating_sub(1))
                .map(|s| s.span.end)
                .unwrap_or(param_start);
            params.push(GenericParam {
                name,
                name_span,
                constraints,
                span: SourceSpan::new(self.file, param_start, end),
            });

            if !matches!(self.peek(), Token::Gt | Token::Eof)
                && self.expect(&Token::Comma).is_none()
            {
                self.diags.push(Diagnostic::error(
                    self.current_span(),
                    "Expected `,` or `>` after type parameter.",
                    "Separate type parameters with `,`: `<T, U>`. Close the list with `>`.",
                    "The type parameter list must end with `>`.",
                ));
                // Recover to something the parser can continue from
                while !matches!(
                    self.peek(),
                    Token::Gt | Token::LParen | Token::LBrace | Token::Eof
                ) {
                    self.advance();
                }
            }
        }

        if self.expect(&Token::Gt).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                "Missing `>` to close the type parameter list.",
                "Write `<T>` — close the angle bracket after the last type parameter.",
                "Every `<` in a type parameter list must be matched with a `>`.",
            ));
        }

        params
    }

    /// Parse a dot-postfix expression: field access, method call, or body operation.
    ///
    /// Dispatches on whether `(` follows the name:
    ///   - No `(` → `Expr::FieldAccess` (pure read, per dot-postfix rule)
    ///   - `(` after `copy` or `freeze` → `Expr::PostfixOp`
    ///   - `(` after anything else → `Expr::MethodCall`
    fn parse_dot_postfix(&mut self, receiver: Expr) -> Expr {
        let start = receiver.span().start;
        self.advance(); // consume `.`

        // Name after the dot
        let (name, name_span) = match self.peek().clone() {
            Token::Identifier(n) => {
                let span = self.current_span();
                self.advance();
                (n, span)
            }
            Token::And | Token::Or | Token::Not => {
                let span = self.current_span();
                let word = token_display(self.peek()).to_string();
                self.advance();
                (word, span)
            }
            _ => {
                let span = self.current_span();
                self.diags.push(Diagnostic::error(
                    span.clone(),
                    format!(
                        "Expected a field or method name after `.`, but found `{}`.",
                        token_display(self.peek())
                    ),
                    "Write a field name (`value.fieldName`) or method call (`value.method()`).",
                    "The `.` is used for field access and method calls — it must be followed by a name.",
                ));
                return Expr::Error(span);
            }
        };

        // No `(` → field access (pure read, no side effects)
        if !matches!(self.peek(), Token::LParen) {
            if let (Expr::Ident(receiver_name, receiver_span), Some(positions)) =
                (&receiver, &mut self.type_positions)
            {
                positions
                    .constant_read_receivers
                    .push(ConstantReadReceiver {
                        receiver_name: receiver_name.clone(),
                        receiver_span: receiver_span.clone(),
                        field_name: name.clone(),
                    });
            }
            let end = name_span.end;
            return Expr::FieldAccess {
                receiver: Box::new(receiver),
                field: name,
                field_span: name_span,
                span: SourceSpan::new(self.file, start, end),
            };
        }

        // `.copy()` and `.freeze()` — body operations, produce PostfixOp
        if let Some(op) = match name.as_str() {
            "copy" => Some(PostfixOpKind::Copy),
            "freeze" => Some(PostfixOpKind::Freeze),
            _ => None,
        } {
            self.advance(); // consume `(`
            if self.expect(&Token::RParen).is_none() {
                self.diags.push(Diagnostic::error(
                    self.current_span(),
                    format!("`.{name}()` takes no arguments."),
                    format!("Write `value.{name}()` with empty parentheses."),
                    format!("`{name}` is a dot-postfix body operation — it acts on the receiver value with no extra arguments."),
                ));
            }
            let end = self
                .tokens
                .get(self.pos.saturating_sub(1))
                .map(|s| s.span.end)
                .unwrap_or(start);
            return Expr::PostfixOp {
                receiver: Box::new(receiver),
                op,
                span: SourceSpan::new(self.file, start, end),
            };
        }

        // Regular method call — `(` is guaranteed here (FieldAccess returned above otherwise).
        let method = name;
        let method_span = name_span;
        // Parse the argument list (reuses parse_call's loop logic)
        self.advance(); // consume `(`
        let mut args = Vec::new();
        let end_span = loop {
            match self.peek() {
                Token::RParen => {
                    let s = self.current_span();
                    self.advance();
                    break s;
                }
                Token::RBrace | Token::Eof => {
                    self.diags.push(Diagnostic::error(
                        self.current_span(),
                        "Missing `)` to close the method argument list.",
                        "Add `)` after the last argument.",
                        "Every `(` in a method call must be matched with a `)`.",
                    ));
                    break self.current_span();
                }
                Token::Comma => {
                    self.advance();
                }
                _ => {
                    args.push(self.parse_expr(0));
                }
            }
        };

        Expr::MethodCall {
            receiver: Box::new(receiver),
            method,
            method_span,
            args,
            span: SourceSpan::new(self.file, start, end_span.end),
        }
    }

    // ── M4: struct literal helpers ──────────────────────────────────────────

    /// True when current position is the start of a map literal:
    /// `{` followed by a string/int/number literal (or backtick string) and then `:`.
    fn peek_is_map_lit_start(&self) -> bool {
        matches!(
            self.tokens.get(self.pos + 1).map(|s| &s.value),
            Some(Token::StringLit(_))
            | Some(Token::IntLit(_))
            | Some(Token::NumberLit(_))
            // test-ratchet: M7 P1 adds BacktickString as a valid map literal key
            | Some(Token::BacktickString(_))
        ) && matches!(
            self.tokens.get(self.pos + 2).map(|s| &s.value),
            Some(Token::Colon)
        )
    }

    /// True when position `offset` from current is the start of a struct literal:
    /// - offset=0: peek at `{`; returns true if the token AFTER `{` is `Identifier Colon`.
    /// - offset=1: peek is already `{`; checks offset+1 and offset+2.
    fn peek_is_struct_lit_start(&self, offset: usize) -> bool {
        // Token at `offset` should be `{`, and the two tokens after that
        // must be `Identifier` then `Colon`.
        let brace_pos = self.pos + offset;
        let ident_pos = brace_pos + 1;
        let colon_pos = brace_pos + 2;
        matches!(
            self.tokens.get(brace_pos).map(|s| &s.value),
            Some(Token::LBrace)
        ) && matches!(
            self.tokens.get(ident_pos).map(|s| &s.value),
            Some(Token::Identifier(_))
        ) && matches!(
            self.tokens.get(colon_pos).map(|s| &s.value),
            Some(Token::Colon)
        )
    }

    /// Report `{{` (a doubled brace) and keep going with the shape value inside it.
    /// Consumes the first `{` and a closing `}` when one follows the inner value, so the
    /// pass always advances and the pair is reported once, not once per brace.
    fn parse_doubled_open_brace(&mut self) -> Expr {
        let first_brace = self.current_span();
        let second_brace = self
            .tokens
            .get(self.pos + 1)
            .map_or(first_brace.clone(), |spanned| spanned.span.clone());
        self.diags.push(Diagnostic::error(
            SourceSpan::new(self.file, first_brace.start, second_brace.end),
            "A doubled `{{` is not valid Yinz.",
            "Write one pair of braces around the fields: `{ id: 1 }` instead of `{{ id: 1 }}`.",
            "A shape value is a single pair of braces around `name: value` fields. A second `{` right after the first has no field name in front of it, so it cannot be read as a value.",
        ));
        self.advance(); // consume the first `{`
        let inner = self.parse_expr(0);
        if matches!(self.peek(), Token::RBrace) {
            self.advance();
        }
        inner
    }

    /// Parse an anonymous struct literal `{ field: value, ... }`.
    ///
    /// Called when we know `{` is followed by `Identifier Colon` (struct literal,
    /// not a block). Consumes the opening `{`.
    fn parse_struct_lit(&mut self) -> Expr {
        let start = self.current_span().start;
        self.advance(); // consume `{`
        let fields = self.parse_struct_lit_fields();
        let end = self
            .tokens
            .get(self.pos.saturating_sub(1))
            .map(|s| s.span.end)
            .unwrap_or(start);
        Expr::StructLit {
            fields,
            span: SourceSpan::new(self.file, start, end),
        }
    }

    /// Parse the field list of a struct literal, including the closing `}`.
    fn parse_struct_lit_fields(&mut self) -> Vec<StructLitField> {
        let mut fields = Vec::new();

        // Empty shape value.
        if matches!(self.peek(), Token::RBrace) {
            self.advance();
            return fields;
        }
        if matches!(self.peek(), Token::Eof) {
            self.diags.push(Diagnostic::error(
                self.eof_span(),
                "Missing `}` to close this shape value.",
                "Add `}` after the last field.",
                "Every `{` in a shape value must be matched with a `}`.",
            ));
            return fields;
        }

        // Parse first field (no leading comma required).
        if let Some(f) = self.parse_struct_lit_one_field() {
            fields.push(f);
        }

        // Subsequent fields — comma required, trailing comma OK.
        loop {
            match self.peek() {
                Token::RBrace => {
                    self.advance();
                    break;
                }
                Token::Eof => {
                    self.diags.push(Diagnostic::error(
                        self.eof_span(),
                        "Missing `}` to close this shape value.",
                        "Add `}` after the last field.",
                        "Every `{` in a shape value must be matched with a `}`.",
                    ));
                    break;
                }
                Token::Comma => {
                    self.advance();
                    if matches!(self.peek(), Token::RBrace) {
                        self.advance();
                        break;
                    }
                    if matches!(self.peek(), Token::Eof) {
                        self.diags.push(Diagnostic::error(
                            self.eof_span(),
                            "Missing `}` to close this shape value.",
                            "Add `}` after the last field.",
                            "Every `{` in a shape value must be matched with a `}`.",
                        ));
                        break;
                    }
                    if let Some(f) = self.parse_struct_lit_one_field() {
                        fields.push(f);
                    }
                }
                _ => {
                    self.diags.push(Diagnostic::error(
                        self.current_span(),
                        "Expected `,` between shape value fields.",
                        "Add a comma after the previous field: `{ a: 1, b: 2 }`",
                        "Shape value fields must be separated by commas. A trailing comma after the last field is also fine.",
                    ));
                    // Invariant: must advance at least one token or exit — never zero-advance + continue.
                    while !matches!(self.peek(), Token::RBrace | Token::Comma | Token::Eof) {
                        self.advance();
                    }
                }
            }
        }
        fields
    }

    /// Parse one `fieldName: value` entry. Returns `None` if the field name is missing
    /// or malformed (diagnostics already emitted; caller must not loop without advancing).
    fn parse_struct_lit_one_field(&mut self) -> Option<StructLitField> {
        let (field_name, name_span) = match self.peek().clone() {
            Token::Identifier(n) => {
                let span = self.current_span();
                self.advance();
                (n, span)
            }
            _ => {
                self.diags.push(Diagnostic::error(
                    self.current_span(),
                    "Expected a field name here.",
                    "Write `{ fieldName: value, ... }` to initialize a shape value.",
                    "Shape values list each field by name followed by `:` and a value.",
                ));
                // Advance to a boundary so the caller's loop can continue safely.
                while !matches!(self.peek(), Token::RBrace | Token::Comma | Token::Eof) {
                    self.advance();
                }
                return None;
            }
        };
        if self.expect(&Token::Colon).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                format!("Expected `:` after field name `{field_name}`."),
                format!("Write `{{ {field_name}: value }}`"),
                "The `:` separates the field name from its value in a shape value.",
            ));
            while !matches!(self.peek(), Token::RBrace | Token::Comma | Token::Eof) {
                self.advance();
            }
            return None;
        }
        let value = self.parse_expr(0);
        Some(StructLitField {
            name: field_name,
            name_span,
            value,
        })
    }

    // ── M5 P3c: map literal ──────────────────────────────────────────────────

    /// Parse `{ "key": value, ... }` into `Expr::MapLit`.
    ///
    /// Called when we know `{` is followed by a non-identifier literal key then `:`.
    fn parse_map_lit(&mut self) -> Expr {
        let start = self.current_span().start;
        self.advance(); // consume `{`
        let mut entries: Vec<(Expr, Expr)> = Vec::new();
        loop {
            match self.peek() {
                Token::RBrace => {
                    let end = self.current_span().end;
                    self.advance();
                    return Expr::MapLit {
                        entries,
                        span: SourceSpan::new(self.file, start, end),
                    };
                }
                Token::Eof => {
                    self.diags.push(Diagnostic::error(
                        self.eof_span(),
                        "Missing `}` to close this map literal.",
                        "Add `}` after the last entry.",
                        "Every `{` in a map literal must be matched with a `}`.",
                    ));
                    break;
                }
                Token::Comma => {
                    self.advance();
                    continue;
                }
                _ => {
                    let key = self.parse_expr(0);
                    if self.expect(&Token::Colon).is_none() {
                        self.diags.push(Diagnostic::error(
                            self.current_span(),
                            "Expected `:` between map key and value.",
                            "Write `{ key: value, ... }` for a map literal.",
                            "Map literals list key-value pairs separated by `:`.",
                        ));
                    }
                    let value = self.parse_expr(0);
                    entries.push((key, value));
                    if !matches!(self.peek(), Token::RBrace | Token::Comma | Token::Eof) {
                        self.diags.push(Diagnostic::error(
                            self.current_span(),
                            "Expected `,` or `}` after map entry.",
                            "Separate entries with `,`: `` { `a`: 1, `b`: 2 } ``",
                            "Map literal entries must be separated by commas.",
                        ));
                    }
                }
            }
        }
        let end = self
            .tokens
            .get(self.pos.saturating_sub(1))
            .map(|s| s.span.end)
            .unwrap_or(start);
        Expr::MapLit {
            entries,
            span: SourceSpan::new(self.file, start, end),
        }
    }

    // ── M6: options declaration ──────────────────────────────────────────────

    /// Parse `options Name { variant1, variant2, ... }`.
    ///
    /// Consumes the `options` token. Tolerant: empty body parses (typeck rejects).
    fn parse_options_decl(&mut self) -> Option<OptionsDecl> {
        let start = self.current_span().start;
        self.advance(); // consume `options`

        let (name, name_span) = match self.peek().clone() {
            Token::Identifier(n) => {
                let sp = self.current_span();
                let name = n.clone();
                self.advance();
                (name, sp)
            }
            _ => {
                self.diags.push(Diagnostic::error(
                    self.current_span(),
                    "Expected a name for the options type.",
                    "Write `options Status { active, inactive }` with a PascalCase name.",
                    "The name identifies the options type in the type system.",
                ));
                return None;
            }
        };

        self.expect(&Token::LBrace)?;

        let mut variants = Vec::new();
        while !matches!(self.peek(), Token::RBrace | Token::Eof) {
            match self.peek().clone() {
                Token::Identifier(v) => {
                    let v_span = self.current_span();
                    let v_name = v.clone();
                    self.advance();
                    // Optional display string: `variantName: \`Display Value\``
                    let display = if matches!(self.peek(), Token::Colon) {
                        self.advance(); // consume `:`
                        match self.peek().clone() {
                            Token::BacktickString(bytes) => {
                                let s = std::str::from_utf8(&bytes).unwrap_or("").to_string();
                                self.advance();
                                Some(s)
                            }
                            _ => {
                                self.diags.push(Diagnostic::error(
                                    self.current_span(),
                                    format!("Expected a display string after `{v_name}:`."),
                                    format!("Write `{v_name}: \\`Display Value\\``"),
                                    "The display string is what `.toString()` returns for this variant.",
                                ));
                                None
                            }
                        }
                    } else {
                        None
                    };
                    variants.push((v_name, v_span, display));
                    // Optional trailing comma or newline-separated (no comma needed)
                    if matches!(self.peek(), Token::Comma) {
                        self.advance();
                    }
                }
                _ => {
                    let span = self.current_span();
                    let tok = self.peek().clone();
                    // Give a specific error when a reserved keyword is used as a variant name.
                    if let Some(kw) = token_as_keyword_name(&tok) {
                        self.diags.push(Diagnostic::error(
                            span,
                            format!("`{kw}` is a reserved keyword and cannot be used as a variant name."),
                            format!("Rename the variant — for example `{kw}Contract` or `{kw}Type`."),
                            "Yinz reserves keywords like `options`, `shape`, `function`, `let`, etc. for the language. Variant names must be plain identifiers.",
                        ));
                    } else {
                        self.diags.push(Diagnostic::error(
                            span,
                            format!("Expected a variant name inside `options {name} {{ ... }}`."),
                            "Write variant names as lowercase identifiers separated by commas.",
                            "Each variant is a named label: `options Status { active, inactive, banned }`.",
                        ));
                    }
                    self.advance();
                }
            }
        }

        let end = self.current_span().end;
        self.expect(&Token::RBrace);

        Some(OptionsDecl {
            name,
            name_span,
            variants,
            span: SourceSpan::new(self.file, start, end),
            is_exported: false, // set to true by parse_module when `export` precedes
            doc: None,          // set by parse_module when preceded by `///` lines
        })
    }

    // ── M4: shape declaration ────────────────────────────────────────────────

    /// Parse a `shape Name [extends Parent] [follows C1, C2] { body }` declaration.
    ///
    /// `is_base` is true when the caller already consumed `base` before calling here.
    /// Consumes the `shape` token itself.
    fn parse_shape_decl(&mut self, is_base: bool) -> Option<ShapeDecl> {
        let start = self.current_span().start;
        self.advance(); // consume `shape`

        // Shape name
        let (name, name_span) = match self.peek().clone() {
            Token::Identifier(n) => {
                let span = self.current_span();
                self.advance();
                (n, span)
            }
            _ => {
                self.diags.push(Diagnostic::error(
                    self.current_span(),
                    "Expected a shape name after `shape`.",
                    "Write `shape Name { ... }` — the name must start with a capital letter.",
                    "Shape names follow Yinz's capital-letter-equals-type rule (Golden Rule 10).",
                ));
                self.recover_to_rbrace();
                let _ = self.expect(&Token::RBrace);
                return None;
            }
        };

        // Optional `<T, U>` type-param list
        let generics = self.parse_generic_params();

        // M6: `shape Name = TypeExpr` — type alias form (union type declarations, etc.)
        if matches!(self.peek(), Token::Eq) {
            self.advance(); // consume `=`
            let alias_ty = self.parse_type();
            // Use the END of the LAST CONSUMED token (mirroring the struct-form's `end`
            // computation below), not `current_span().start` (the START of the NEXT
            // unconsumed token). Comments are lexed separately as trivia and never appear
            // in `self.tokens`, so `current_span().start` silently jumps past any comment
            // sitting between the alias type and the next real token — over-extending this
            // declaration's span to swallow it. The formatter's union-alias arm reads
            // `ShapeDecl.span.end` to decide where the declaration's own text ends, and a
            // swallowed comment falls BEFORE that endpoint, so
            // `comment_merge::CommentContext::between` never sees it as available for the
            // next item — the comment is silently dropped, not merely misplaced.
            let end = self
                .tokens
                .get(self.pos.saturating_sub(1))
                .map(|s| s.span.end)
                .unwrap_or(start);
            return Some(ShapeDecl {
                name,
                name_span,
                is_base,
                generics,
                extends: None,
                follows: vec![],
                fields: vec![],
                contract_sigs: vec![],
                alias_ty: Some(alias_ty),
                span: SourceSpan::new(self.file, start, end),
                is_exported: false, // set to true by parse_module when `export` precedes
                doc: None,          // set by parse_module when preceded by `///` lines
            });
        }

        // Optional `extends Parent`
        let extends = if matches!(self.peek(), Token::Extends) {
            self.advance(); // consume `extends`
            match self.peek().clone() {
                Token::Identifier(parent) => {
                    let span = self.current_span();
                    self.advance();
                    Some((parent, span))
                }
                _ => {
                    self.diags.push(Diagnostic::error(
                        self.current_span(),
                        "Expected a parent shape name after `extends`.",
                        "Write `shape Child extends Parent { ... }`.",
                        "`extends` is data-only inheritance — the child shape inherits all of the parent's fields.",
                    ));
                    None
                }
            }
        } else {
            None
        };

        // Optional `follows Contract1, Contract2, ...`
        let mut follows = Vec::new();
        if matches!(self.peek(), Token::Follows) {
            self.advance(); // consume `follows`
            loop {
                match self.peek().clone() {
                    Token::Identifier(contract) => {
                        let span = self.current_span();
                        self.advance();
                        follows.push((contract, span));
                        if !matches!(self.peek(), Token::Comma) {
                            break;
                        }
                        self.advance(); // consume `,`
                    }
                    _ => {
                        self.diags.push(Diagnostic::error(
                            self.current_span(),
                            "Expected a contract name after `follows`.",
                            "Write `shape Player follows Damageable { ... }`.",
                            "`follows` lists contract shapes whose bare-signature declarations this shape satisfies.",
                        ));
                        break;
                    }
                }
            }
        }

        // `{`
        if self.expect(&Token::LBrace).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                format!("Expected `{{` to open `shape {name}`'s body."),
                format!("Write `shape {name} {{ ... }}`"),
                "Shape bodies start with `{` and end with `}`.",
            ));
            return None;
        }

        // Shape body: fields and contract signatures
        let mut fields = Vec::new();
        let mut contract_sigs = Vec::new();
        let mut field_doc_buffer: Vec<String> = Vec::new();

        loop {
            match self.peek().clone() {
                Token::DocComment {
                    content,
                    break_after,
                } => {
                    self.advance();
                    if break_after {
                        field_doc_buffer.clear();
                    } else {
                        field_doc_buffer.push(content);
                    }
                    continue;
                }
                Token::RBrace => {
                    self.advance();
                    break;
                }
                Token::Eof => {
                    self.diags.push(Diagnostic::error(
                        self.eof_span(),
                        format!("Missing `}}` to close `shape {name}`."),
                        "Add `}` at the end of the shape body.",
                        "Every `{` must be matched with a `}`.",
                    ));
                    break;
                }
                Token::Function => {
                    // `function` inside a shape body is a compile error in Yinz.
                    let span = self.current_span();
                    self.diags.push(Diagnostic::error(
                        span,
                        "Method bodies cannot be declared inside a shape.",
                        "Move this function outside the shape, then call it with dot syntax: `value.method()`.",
                        "Yinz is not object-oriented — shapes hold data and bare contract signatures only. Methods are standalone functions.",
                    ));
                    // Skip the whole function decl body for recovery
                    while !matches!(self.peek(), Token::RBrace | Token::Eof) {
                        if matches!(self.peek(), Token::LBrace) {
                            self.advance();
                            self.recover_to_rbrace();
                            let _ = self.expect(&Token::RBrace);
                        } else {
                            self.advance();
                        }
                    }
                }
                Token::Hidden => {
                    // `hidden fieldName: Type = default`
                    let doc = Self::take_doc(&mut field_doc_buffer);
                    let field_start = self.current_span().start;
                    self.advance(); // consume `hidden`
                                    // Top-level `shape`/`base shape` field — a fresh root type context,
                                    // same as a function param type (depth 0), never nested inside another
                                    // type being parsed.
                    if let Some(mut field) = self.parse_field_decl(true, field_start, 0) {
                        field.doc = doc;
                        fields.push(field);
                    }
                }
                Token::Identifier(_) => {
                    // Could be a field `name: Type` or a contract sig `name(...)  -> Type`.
                    // Lookahead: Identifier Colon → field; Identifier LParen → contract sig.
                    let doc = Self::take_doc(&mut field_doc_buffer);
                    let field_start = self.current_span().start;
                    match self.peek_ahead(1) {
                        Token::Colon => {
                            // Same rationale as the `hidden` arm above — fresh root, depth 0.
                            if let Some(mut field) = self.parse_field_decl(false, field_start, 0) {
                                field.doc = doc;
                                fields.push(field);
                            }
                        }
                        Token::LParen => {
                            field_doc_buffer.clear(); // contract sigs don't carry field docs
                            if let Some(sig) = self.parse_contract_sig() {
                                contract_sigs.push(sig);
                            }
                        }
                        _ => {
                            let span = self.current_span();
                            self.diags.push(Diagnostic::error(
                                span,
                                "Expected a field declaration (`name: Type`) or a contract signature (`name(...)  -> Type`) here.",
                                "Shape bodies contain fields and optional bare method signatures.",
                                "Only data fields and contract method signatures are allowed inside a shape — no implementations.",
                            ));
                            self.advance();
                        }
                    }
                }
                _ => {
                    let span = self.current_span();
                    self.diags.push(Diagnostic::error(
                        span,
                        format!("Unexpected `{}` inside shape body.", token_display(self.peek())),
                        "Shape bodies contain fields (`name: Type`) and optional contract signatures.",
                        "Only data fields and bare method signatures are allowed inside a shape.",
                    ));
                    self.advance();
                }
            }
        }

        let end = self
            .tokens
            .get(self.pos.saturating_sub(1))
            .map(|s| s.span.end)
            .unwrap_or(start);
        Some(ShapeDecl {
            name,
            name_span,
            is_base,
            generics,
            extends,
            follows,
            fields,
            contract_sigs,
            alias_ty: None,
            span: SourceSpan::new(self.file, start, end),
            is_exported: false, // set to true by parse_module when `export` precedes
            doc: None,          // set by parse_module when preceded by `///` lines
        })
    }

    /// Parse a field declaration `[hidden] name: Type [= default]`.
    /// `depth` is the type-nesting depth this field's TYPE starts parsing at — 0 for a
    /// field on a top-level `shape`/`base shape` declaration (a fresh root context, same
    /// as a function param type), or the enclosing anonymous-inline-shape-type's depth + 1
    /// when called from `parse_type_with_depth`'s `Token::LBrace` arm — threading this
    /// is what makes the 16-level generic-nesting cap bound `{ a: { a: ... } }`
    /// field-type recursion too.
    fn parse_field_decl(
        &mut self,
        is_hidden: bool,
        field_start: usize,
        depth: u8,
    ) -> Option<FieldDecl> {
        let (name, name_span) = match self.peek().clone() {
            Token::Identifier(n) => {
                let span = self.current_span();
                self.advance();
                (n, span)
            }
            _ => {
                let span = self.current_span();
                let tok = self.peek().clone();
                if let Some(kw) = token_as_keyword_name(&tok) {
                    self.diags.push(Diagnostic::error(
                        span,
                        format!("`{kw}` is a reserved keyword and cannot be used as a field name."),
                        format!("Rename the field — for example `{kw}Type` or `{kw}Value`."),
                        "Yinz reserves keywords for the language. Field names must be plain identifiers.",
                    ));
                } else {
                    self.diags.push(Diagnostic::error(
                        span,
                        "Expected a field name.",
                        "Write `fieldName: Type` to declare a field.",
                        "Fields need a name and a type.",
                    ));
                }
                return None;
            }
        };

        if self.expect(&Token::Colon).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                format!("Expected `:` after field name `{name}`."),
                format!("Write `{name}: Type`"),
                "The `:` separates the field name from its type.",
            ));
            return None;
        }

        let ty_start = self.current_span().start;
        let ty = self.parse_type_at_depth(depth);
        let ty_end = self
            .tokens
            .get(self.pos.saturating_sub(1))
            .map(|s| s.span.end)
            .unwrap_or(ty_start);
        let ty_span = SourceSpan::new(self.file, ty_start, ty_end);

        // Optional `= default` (only valid for hidden fields; typeck enforces this)
        let default = if matches!(self.peek(), Token::Eq) {
            self.advance(); // consume `=`
            Some(self.parse_expr(0))
        } else {
            None
        };

        let end = default.as_ref().map(|e| e.span().end).unwrap_or(ty_end);
        Some(FieldDecl {
            name,
            name_span,
            ty,
            ty_span,
            is_hidden,
            default,
            span: SourceSpan::new(self.file, field_start, end),
            doc: None, // set by parse_shape_body when preceded by `///` lines
        })
    }

    /// Parse a bare contract method signature `name([share|lend|give] self[, params]) -> Type`.
    ///
    /// No `function` keyword; no body. Example: `greet(share self) -> string`
    fn parse_contract_sig(&mut self) -> Option<ContractSig> {
        let start = self.current_span().start;
        let (name, name_span) = match self.peek().clone() {
            Token::Identifier(n) => {
                let span = self.current_span();
                self.advance();
                (n, span)
            }
            _ => return None,
        };

        self.expect(&Token::LParen)?;

        // Optional receiver: `share self` / `lend self` / `give self`
        let mut receiver = None;
        let mut params = Vec::new();

        if !matches!(self.peek(), Token::RParen | Token::Eof) {
            // Check for ownership modifier + `self`
            let ownership_kw = if let Token::Identifier(kw) = self.peek().clone() {
                match kw.as_str() {
                    "share" | "lend" | "give" => {
                        let k = kw.clone();
                        self.advance();
                        Some(k)
                    }
                    _ => None,
                }
            } else {
                None
            };

            if matches!(self.peek(), Token::SelfValue) {
                self.advance(); // consume `self`
                receiver = ownership_kw.as_deref().map(|kw| match kw {
                    "share" => ReceiverKind::Share,
                    "lend" => ReceiverKind::Lend,
                    "give" => ReceiverKind::Give,
                    _ => ReceiverKind::Share,
                });
                // Consume optional `,` after self
                let _ = self.expect(&Token::Comma);
            } else {
                // Not `self` — put back the ownership keyword as an error note
                // and parse as a normal param list.
                // (Edge case: user wrote `name(int)` without self — typeck catches it)
            }

            // Remaining params
            while !matches!(self.peek(), Token::RParen | Token::Eof) {
                let param_start = self.current_span().start;
                let own = if let Token::Identifier(kw) = self.peek().clone() {
                    match kw.as_str() {
                        "share" => {
                            self.advance();
                            Some(OwnershipModifier::Share)
                        }
                        "lend" => {
                            self.advance();
                            Some(OwnershipModifier::Lend)
                        }
                        "give" => {
                            self.advance();
                            Some(OwnershipModifier::Give)
                        }
                        _ => None,
                    }
                } else {
                    None
                };

                let (pname, pname_span) = match self.peek().clone() {
                    Token::Identifier(n) => {
                        let s = self.current_span();
                        self.advance();
                        (n, s)
                    }
                    _ => break,
                };
                if self.expect(&Token::Colon).is_none() {
                    break;
                }
                let ty_s = self.current_span().start;
                let ty = self.parse_type();
                let ty_e = self
                    .tokens
                    .get(self.pos.saturating_sub(1))
                    .map(|s| s.span.end)
                    .unwrap_or(ty_s);
                params.push(Param {
                    name: pname,
                    name_span: pname_span,
                    ownership: own,
                    ty,
                    ty_span: SourceSpan::new(self.file, ty_s, ty_e),
                    span: SourceSpan::new(self.file, param_start, ty_e),
                });
                if !matches!(self.peek(), Token::RParen) {
                    let _ = self.expect(&Token::Comma);
                }
            }
        }

        if self.expect(&Token::RParen).is_none() {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                format!("Missing `)` to close contract signature `{name}`."),
                "Add `)` after the last parameter.",
                "Every `(` in a contract signature must be matched with a `)`.",
            ));
        }

        // `-> ReturnType`
        let return_type = if matches!(self.peek(), Token::Arrow) {
            self.advance(); // consume `->`
            self.parse_type()
        } else {
            self.diags.push(Diagnostic::error(
                self.current_span(),
                format!("Contract signature `{name}` is missing a return type."),
                format!("Add `-> Nothing` or `-> ReturnType`: `{name}(share self) -> Nothing`"),
                "Contract signatures must declare their return type — the compiler needs it to verify implementing functions.",
            ));
            Type::Error
        };

        let end = self
            .tokens
            .get(self.pos.saturating_sub(1))
            .map(|s| s.span.end)
            .unwrap_or(start);
        Some(ContractSig {
            name,
            name_span,
            receiver,
            params,
            return_type,
            span: SourceSpan::new(self.file, start, end),
        })
    }

    fn consume_bin_op(&mut self) -> BinOpKind {
        let op = match self.peek() {
            Token::Plus => BinOpKind::Add,
            Token::Minus => BinOpKind::Sub,
            Token::Star => BinOpKind::Mul,
            Token::Slash => BinOpKind::Div,
            Token::Percent => BinOpKind::Rem,
            Token::Lt => BinOpKind::Lt,
            Token::LtEq => BinOpKind::LtEq,
            Token::Gt => BinOpKind::Gt,
            Token::GtEq => BinOpKind::GtEq,
            Token::EqEq => BinOpKind::EqEq,
            Token::NotEq => BinOpKind::NotEq,
            Token::And => BinOpKind::And,
            Token::Or => BinOpKind::Or,
            Token::Amp => BinOpKind::BitAnd,
            Token::Pipe => BinOpKind::BitOr,
            Token::Caret => BinOpKind::BitXor,
            Token::LtLt => BinOpKind::Shl,
            Token::GtGt => BinOpKind::Shr,
            _ => unreachable!("consume_bin_op called on non-operator token"),
        };
        self.advance();
        op
    }
}

/// Return the left and right binding powers for an infix binary operator token.
///
/// The BP values encode the precedence table from `spec/operators.md`.
/// Higher values bind more tightly. Left-associativity is achieved by
/// making rbp = lbp + 1 so the same-level operator on the right stops recursion.
///
/// `spec/operators.md` level → BP mapping (level 12 = loosest, level 3 = tightest):
///   level 12 `or`         → lbp=2,  rbp=3
///   level 11 `and`        → lbp=4,  rbp=5
///   level 10 `|`          → lbp=6,  rbp=7
///   level  9 `^`          → lbp=8,  rbp=9
///   level  8 `&`          → lbp=10, rbp=11
///   level  7 `==` `!=`    → lbp=12, rbp=13
///   level  6 `<` `>` etc. → lbp=14, rbp=15
///   level  5 `<<` `>>`    → lbp=16, rbp=17
///   level  4 `+` `-`      → lbp=18, rbp=19
///   level  3 `*` `/` `%`  → lbp=20, rbp=21
pub const IS_CHECK_BP: u8 = 12;

const NOT_OPERAND_BP: u8 = 4;

const NOT_OPERAND_MAX_CONTEXT_BP: u8 = 5;

pub fn infix_bp(tok: &Token) -> Option<(u8, u8)> {
    match tok {
        Token::Or => Some((2, 3)),
        Token::And => Some((4, 5)),
        Token::Pipe => Some((6, 7)),
        Token::Caret => Some((8, 9)),
        Token::Amp => Some((10, 11)),
        Token::EqEq | Token::NotEq => Some((12, 13)),
        Token::Lt | Token::Gt | Token::LtEq | Token::GtEq => Some((14, 15)),
        Token::LtLt | Token::GtGt => Some((16, 17)),
        Token::Plus | Token::Minus => Some((18, 19)),
        Token::Star | Token::Slash | Token::Percent => Some((20, 21)),
        _ => None,
    }
}

/// If `tok` is a reserved keyword token, return its text so callers can emit
/// "X is a reserved keyword" errors instead of generic "expected identifier".
fn token_as_keyword_name(tok: &Token) -> Option<&'static str> {
    match tok {
        Token::Function => Some("function"),
        Token::Let => Some("let"),
        Token::Const => Some("const"),
        Token::True => Some("true"),
        Token::False => Some("false"),
        Token::If => Some("if"),
        Token::When => Some("when"),
        Token::Else => Some("else"),
        Token::While => Some("while"),
        Token::For => Some("for"),
        Token::In => Some("in"),
        Token::Return => Some("return"),
        Token::Shape => Some("shape"),
        Token::Follows => Some("follows"),
        Token::Extends => Some("extends"),
        Token::Base => Some("base"),
        Token::Hidden => Some("hidden"),
        Token::Dynamic => Some("dynamic"),
        Token::None => Some("none"),
        Token::Options => Some("options"),
        Token::Is => Some("is"),
        Token::Errors => Some("errors"),
        Token::Wait => Some("wait"),
        Token::Background => Some("background"),
        Token::Import => Some("import"),
        Token::Export => Some("export"),
        Token::Sensitive => Some("sensitive"),
        Token::And => Some("and"),
        Token::Or => Some("or"),
        Token::Not => Some("not"),
        _ => None,
    }
}

pub(crate) fn token_display(tok: &Token) -> &str {
    match tok {
        Token::Function => "function",
        Token::Identifier(_) => "identifier",
        Token::StringLit(_) => "string literal",
        Token::LParen => "(",
        Token::RParen => ")",
        Token::LBrace => "{",
        Token::RBrace => "}",
        Token::Arrow => "->",
        Token::Eof => "end of file",
        Token::Let => "let",
        Token::Const => "const",
        Token::True => "true",
        Token::False => "false",
        Token::IntLit(_) => "integer literal",
        Token::NumberLit(_) => "number literal",
        Token::Plus => "+",
        Token::Minus => "-",
        Token::Star => "*",
        Token::Slash => "/",
        Token::Percent => "%",
        Token::EqEq => "==",
        Token::NotEq => "!=",
        Token::Lt => "<",
        Token::LtEq => "<=",
        Token::Gt => ">",
        Token::GtEq => ">=",
        Token::And => "and",
        Token::Or => "or",
        Token::Not => "not",
        Token::Amp => "&",
        Token::Pipe => "|",
        Token::Caret => "^",
        Token::Tilde => "~",
        Token::LtLt => "<<",
        Token::GtGt => ">>",
        Token::Eq => "=",
        Token::Colon => ":",
        Token::Dot => ".",
        Token::LBracket => "[",
        Token::RBracket => "]",
        Token::Comma => ",",
        Token::If => "if",
        Token::When => "when",
        Token::Else => "else",
        Token::While => "while",
        Token::For => "for",
        Token::In => "in",
        Token::Return => "return",
        Token::FatArrow => "=>",
        Token::Shape => "shape",
        Token::Follows => "follows",
        Token::Extends => "extends",
        Token::Base => "base",
        Token::Hidden => "hidden",
        Token::Dynamic => "dynamic",
        Token::SelfType => "Self",
        Token::SelfValue => "self",
        Token::None => "none",
        Token::Options => "options",
        Token::Is => "is",
        // M7 P1: backtick strings + errors keyword
        Token::BacktickString(_) => "string literal",
        Token::InterpolationStart => "${",
        Token::InterpolationEnd => "}",
        Token::Errors => "errors",
        // M8 P1: modules + sensitive + concurrency keywords
        Token::Import => "import",
        Token::Export => "export",
        Token::Sensitive => "sensitive",
        Token::Wait => "wait",
        Token::Background => "background",
        Token::DocComment { .. } => "doc comment",
    }
}

fn wrap_bare_sleep_in_implicit_wait(statement_expr: Expr) -> Expr {
    let is_bare_sleep_call = matches!(
        &statement_expr,
        Expr::Call(call) if matches!(&call.callee, Expr::Ident(name, _) if name == "sleep")
    );
    if !is_bare_sleep_call {
        return statement_expr;
    }
    let call_span = statement_expr.span().clone();
    Expr::Wait(Box::new(statement_expr), call_span)
}
