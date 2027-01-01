use ynz_ast::nodes::{BinOpKind, Expr, Item, MatchPatternKind, Stmt, Type, UnaryOpKind};
use ynz_diagnostics::DiagnosticKind;
use ynz_parser::{parse_query, CompilerDb, ParseOutput, SourceFile};

fn parse(source: &str) -> ParseOutput {
    let db = CompilerDb::default();
    let source_file = SourceFile::new(&db, "union_or.ynz".to_string(), source.to_string());
    (*parse_query(&db, source_file)).clone()
}

fn condition_of(condition: &str) -> (Expr, ParseOutput) {
    let output = parse(&format!(
        "function entrypoint() -> Nothing {{ if ({condition}) {{ return }} }}"
    ));
    let Item::Function(function) = &output.module.items[0] else {
        panic!("expected a function");
    };
    let Stmt::If { cond, .. } = &function.body.stmts[0] else {
        panic!("expected an if, got {:?}", function.body.stmts[0]);
    };
    (cond.clone(), output)
}

fn shown(expr: &Expr) -> String {
    match expr {
        Expr::Ident(name, _) => name.clone(),
        Expr::Is { expr, types, .. } => {
            let listed: Vec<&str> = types.iter().map(|listed| listed.name.as_str()).collect();
            format!("Is({}:[{}])", shown(expr), listed.join(","))
        }
        Expr::BinOp { op, lhs, rhs, .. } => {
            let name = match op {
                BinOpKind::Or => "Or",
                BinOpKind::And => "And",
                BinOpKind::EqEq => "Eq",
                BinOpKind::BitOr => "BitOr",
                other => panic!("unexpected operator {other:?}"),
            };
            format!("{name}({},{})", shown(lhs), shown(rhs))
        }
        Expr::UnaryOp {
            op: UnaryOpKind::Not,
            operand,
            ..
        } => format!("Not({})", shown(operand)),
        Expr::FieldAccess {
            receiver, field, ..
        } => format!("{}.{field}", shown(receiver)),
        Expr::MethodCall {
            receiver, method, ..
        } => format!("{}.{method}()", shown(receiver)),
        Expr::IntLit(value, _) => value.to_string(),
        other => panic!("unexpected expression {other:?}"),
    }
}

fn pipe_errors(output: &ParseOutput) -> Vec<&ynz_diagnostics::Diagnostic> {
    output
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.kind == Some(DiagnosticKind::UnionWrittenWithPipe))
        .collect()
}

macro_rules! condition_cases {
    ($($name:ident: $condition:expr => $expected:expr,)*) => {$(
        #[test]
        fn $name() {
            let (cond, output) = condition_of($condition);
            assert_eq!(output.diagnostics.len(), 0, "{:?}", output.diagnostics);
            assert_eq!(shown(&cond), $expected);
        }
    )*};
}

condition_cases! {
    high_is_list_of_two_is_one_check: "fig is Circle or Square" => "Is(fig:[Circle,Square])",
    high_is_list_of_three_is_one_check: "fig is Circle or Square or Triangle" => "Is(fig:[Circle,Square,Triangle])",
    high_lowercase_name_after_or_starts_a_second_check: "a is Circle or b is Square" => "Or(Is(a:[Circle]),Is(b:[Square]))",
    high_plain_yes_no_or_after_an_is_check: "a is Circle or ready" => "Or(Is(a:[Circle]),ready)",
    high_capitalised_name_followed_by_a_dot_is_an_expression: "a is Circle or Status.active == s" => "Or(Is(a:[Circle]),Eq(Status.active,s))",
    high_and_after_an_is_list_applies_to_the_whole_check: "fig is Circle or Square and big" => "And(Is(fig:[Circle,Square]),big)",
    high_not_covers_the_whole_is_list: "not fig is Circle or Square" => "Not(Is(fig:[Circle,Square]))",
    high_or_method_after_a_dot_is_a_member_name: "a is Circle or fig.or(fallback)" => "Or(Is(a:[Circle]),fig.or())",
    high_one_type_is_check_is_unchanged: "fig is Circle" => "Is(fig:[Circle])",
    high_bit_or_between_numbers_is_not_a_union: "(1 | 2) == mask" => "Eq(BitOr(1,2),mask)",
}

#[test]
fn high_union_type_reads_or_wherever_a_type_goes() {
    let output = parse(
        "shape Shape = Circle or Square or Triangle\n\
         shape Holder { held: Circle or Square }\n\
         function pick(first: Circle or Nothing) -> Square or Nothing {\n  let local: Circle or Square = first\n  return none\n}\n",
    );
    assert_eq!(output.diagnostics.len(), 0, "{:?}", output.diagnostics);
    let Item::ShapeDecl(shape) = &output.module.items[0] else {
        panic!("expected a shape");
    };
    let Some(Type::Union { variants, .. }) = &shape.alias_ty else {
        panic!("expected a union alias, got {:?}", shape.alias_ty);
    };
    assert_eq!(variants.len(), 3);
}

#[test]
fn high_pipe_between_types_is_one_error_that_shows_the_union_with_or() {
    let output = parse("shape Shape = Circle | Square | Triangle\n");
    let errors = pipe_errors(&output);
    assert_eq!(output.diagnostics.len(), 1, "{:?}", output.diagnostics);
    assert_eq!(errors.len(), 1);
    assert_eq!(
        errors[0].what,
        "`|` is not how Yinz writes \"one of these types\"."
    );
    assert_eq!(
        errors[0].what_instead,
        "Write `Circle or Square or Triangle`."
    );
    let pipe_start = "shape Shape = Circle ".len();
    assert_eq!(
        (errors[0].span.start, errors[0].span.end),
        (pipe_start, pipe_start + 1)
    );
    let Item::ShapeDecl(shape) = &output.module.items[0] else {
        panic!("expected a shape");
    };
    assert!(matches!(&shape.alias_ty, Some(Type::Union { variants, .. }) if variants.len() == 3));
}

#[test]
fn high_pipe_in_a_parameter_type_keeps_generic_text_in_the_rewritten_union() {
    let output = parse("function f(x: Map<String, Int> | Nothing) -> Nothing { }\n");
    let errors = pipe_errors(&output);
    assert_eq!(output.diagnostics.len(), 1, "{:?}", output.diagnostics);
    assert_eq!(
        errors[0].what_instead,
        "Write `Map<String, Int> or Nothing`."
    );
}

#[test]
fn high_pipe_in_an_is_list_is_one_error_and_still_lists_both_types() {
    let (cond, output) = condition_of("fig is Circle | Square");
    let errors = pipe_errors(&output);
    assert_eq!(output.diagnostics.len(), 1, "{:?}", output.diagnostics);
    assert_eq!(errors[0].what_instead, "Write `Circle or Square`.");
    assert_eq!(shown(&cond), "Is(fig:[Circle,Square])");
}

#[test]
fn high_two_unions_each_get_their_own_error() {
    let output = parse("shape A = X | Y\nshape B = Y | Z\n");
    assert_eq!(pipe_errors(&output).len(), 2);
    assert_eq!(output.diagnostics.len(), 2, "{:?}", output.diagnostics);
}

#[test]
fn high_joined_is_line_in_a_when_is_one_error_with_no_cascade() {
    let output = parse(
        "function entrypoint() -> Nothing {\n  when (figure) {\n    is Circle or Square => print(1)\n    else => print(2)\n  }\n}\n",
    );
    assert_eq!(output.diagnostics.len(), 1, "{:?}", output.diagnostics);
    let error = &output.diagnostics.iter().next().unwrap();
    assert_eq!(error.kind, Some(DiagnosticKind::OrInWhenArm));
    assert_eq!(
        error.what,
        "An `is` line in a `when` takes one type, so `or` can't join `Circle` and `Square` here."
    );
    assert_eq!(
        error.what_instead,
        "Write one line per case: `is Circle => …` and `is Square => …`."
    );
    let Item::Function(function) = &output.module.items[0] else {
        panic!("expected a function");
    };
    let Stmt::Match { arms, else_arm, .. } = &function.body.stmts[0] else {
        panic!("expected a when");
    };
    assert_eq!(arms.len(), 1);
    assert!(matches!(&arms[0].pattern.kind, MatchPatternKind::Is(first) if first.name == "Circle"));
    assert!(else_arm.is_some());
}

#[test]
fn high_joined_is_line_after_a_one_line_arm_body_starts_a_new_arm() {
    let output = parse(
        "function entrypoint() -> Nothing {\n  when (figure) {\n    is Circle => print(1)\n    is Square or Triangle or Hexagon => print(2)\n  }\n}\n",
    );
    assert_eq!(output.diagnostics.len(), 1, "{:?}", output.diagnostics);
    let error = output.diagnostics.iter().next().unwrap();
    assert_eq!(
        error.what,
        "An `is` line in a `when` takes one type, so `or` can't join `Square`, `Triangle` and `Hexagon` here."
    );
    let Item::Function(function) = &output.module.items[0] else {
        panic!("expected a function");
    };
    let Stmt::Match { arms, .. } = &function.body.stmts[0] else {
        panic!("expected a when");
    };
    assert_eq!(arms.len(), 2);
}
