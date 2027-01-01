use std::collections::HashMap;

use proptest::prelude::*;
use ynz_ast::nodes::{BinOpKind, Block, Expr, Item, Stmt, UnaryOpKind};
use ynz_diagnostics::SourceSpan;
use ynz_parser::{CompilerDb, SourceFile};
use ynz_typeck::int_ranges::IntRangeFacts;
use ynz_typeck::{check_query, int_range_query};

const LOOP_BOUND_SAMPLES: [i64; 5] = [-3, 0, 1, 5, 40];
const EXTREME_SAMPLES: [i64; 11] = [
    i64::MIN,
    i64::MIN + 1,
    -1_000_000_007,
    -1,
    0,
    1,
    3,
    1 << 31,
    1 << 62,
    i64::MAX - 1,
    i64::MAX,
];
const INTERESTING_LITERALS: [i64; 14] = [
    0,
    1,
    2,
    7,
    9,
    -1,
    -5,
    1 << 31,
    -(1 << 32),
    1 << 62,
    -(1 << 62),
    i64::MAX,
    i64::MIN + 1,
    3_074_457_345_618_258_602,
];

#[derive(Clone, Debug)]
enum Generated {
    Literal(i64),
    Variable(usize),
    Binary(char, Box<Generated>, Box<Generated>),
    RemainderByConstant(Box<Generated>, i64),
}

fn render(expression: &Generated, names: &[&str]) -> String {
    match expression {
        Generated::Literal(value) if *value < 0 => format!("(-{})", value.unsigned_abs()),
        Generated::Literal(value) => value.to_string(),
        Generated::Variable(index) => names[index % names.len()].to_string(),
        Generated::Binary(operator, left, right) => format!(
            "({} {operator} {})",
            render(left, names),
            render(right, names)
        ),
        Generated::RemainderByConstant(operand, divisor) if *divisor < 0 => {
            format!(
                "({} % (-{}))",
                render(operand, names),
                divisor.unsigned_abs()
            )
        }
        Generated::RemainderByConstant(operand, divisor) => {
            format!("({} % {divisor})", render(operand, names))
        }
    }
}

fn expression_strategy() -> impl Strategy<Value = Generated> {
    let leaf = prop_oneof![
        proptest::sample::select(INTERESTING_LITERALS.to_vec()).prop_map(Generated::Literal),
        (0usize..8).prop_map(Generated::Variable),
    ];
    leaf.prop_recursive(3, 12, 2, |inner| {
        prop_oneof![
            (
                proptest::sample::select(vec!['+', '-', '*']),
                inner.clone(),
                inner.clone()
            )
                .prop_map(|(operator, left, right)| Generated::Binary(
                    operator,
                    Box::new(left),
                    Box::new(right)
                )),
            (inner, proptest::sample::select(vec![2i64, 3, 7, 9, -2, -7])).prop_map(
                |(operand, divisor)| Generated::RemainderByConstant(Box::new(operand), divisor)
            ),
        ]
    })
}

#[derive(Clone, Debug)]
struct GeneratedProgram {
    first_let: Generated,
    second_let: Generated,
    accumulator_start: i64,
    counter_start: i64,
    loop_bound_is_parameter: bool,
    loop_bound_literal: u8,
    loop_step: u8,
    condition_expression: Generated,
    condition_literal: i64,
    accumulator_terms: Vec<(bool, Generated)>,
    range_start: u8,
    range_end_is_parameter: bool,
    range_end_literal: u8,
    range_term: Generated,
    guard_low: i64,
    guard_high: i64,
    guarded_term: Generated,
}

fn program_strategy() -> impl Strategy<Value = GeneratedProgram> {
    let small_literal = proptest::sample::select(vec![0i64, 1, 2, 3, 100, -4, 1 << 40]);
    (
        (expression_strategy(), expression_strategy()),
        (
            proptest::sample::select(INTERESTING_LITERALS.to_vec()),
            0i64..4,
            any::<bool>(),
            0u8..30,
            1u8..4,
        ),
        (
            expression_strategy(),
            proptest::sample::select(vec![0i64, -1, 5, 1 << 62, -(1 << 62)]),
        ),
        proptest::collection::vec((any::<bool>(), expression_strategy()), 1..3),
        (0u8..10, any::<bool>(), 0u8..30, expression_strategy()),
        (small_literal.clone(), small_literal, expression_strategy()),
    )
        .prop_map(
            |(
                (first_let, second_let),
                (
                    accumulator_start,
                    counter_start,
                    loop_bound_is_parameter,
                    loop_bound_literal,
                    loop_step,
                ),
                (condition_expression, condition_literal),
                accumulator_terms,
                (range_start, range_end_is_parameter, range_end_literal, range_term),
                (guard_low, guard_high, guarded_term),
            )| GeneratedProgram {
                first_let,
                second_let,
                accumulator_start,
                counter_start,
                loop_bound_is_parameter,
                loop_bound_literal,
                loop_step,
                condition_expression,
                condition_literal,
                accumulator_terms,
                range_start,
                range_end_is_parameter,
                range_end_literal,
                range_term,
                guard_low,
                guard_high,
                guarded_term,
            },
        )
}

fn program_text(program: &GeneratedProgram) -> String {
    let lets_one = ["m"];
    let lets_two = ["m", "first"];
    let loop_names = ["i", "m", "first", "second"];
    let range_names = ["k", "m", "first", "second"];
    let guarded_names = ["m", "first", "second", "acc"];
    let condition_names = ["acc", "i", "m", "first", "second"];
    let bound = if program.loop_bound_is_parameter {
        "n".to_string()
    } else {
        program.loop_bound_literal.to_string()
    };
    let range_end = if program.range_end_is_parameter {
        "n".to_string()
    } else {
        program.range_end_literal.to_string()
    };
    let mut accumulate = String::from("acc");
    for (is_subtraction, term) in &program.accumulator_terms {
        accumulate.push_str(if *is_subtraction { " - " } else { " + " });
        accumulate.push_str(&render(term, &loop_names));
    }
    format!(
        "function f(n: Int, m: Int) -> Int {{
  let first: Int = {}
  let second: Int = {}
  let acc: Int = {}
  let i: Int = {}
  while (({}) > {} and i < {bound}) {{
    acc = {accumulate}
    i = i + {}
  }}
  for (k in range({}, {range_end})) {{
    acc = acc + {}
  }}
  if (m > {}) {{
    if (m < {}) {{
      acc = acc + {}
    }}
  }}
  return acc
}}

function entrypoint() -> Nothing {{
  print(f(1, 2).toString())
}}
",
        render(&program.first_let, &lets_one),
        render(&program.second_let, &lets_two),
        render(&Generated::Literal(program.accumulator_start), &lets_one),
        program.counter_start,
        render(&program.condition_expression, &condition_names),
        render(&Generated::Literal(program.condition_literal), &lets_one),
        program.loop_step,
        program.range_start,
        render(&program.range_term, &range_names),
        program.guard_low,
        program.guard_high,
        render(&program.guarded_term, &guarded_names),
    )
}

struct Aborted;

struct Interpreter<'facts> {
    facts: &'facts IntRangeFacts,
    violations: Vec<String>,
    steps: usize,
}

enum Flow {
    Next,
    Return(i128),
}

impl Interpreter<'_> {
    fn spend_step(&mut self) -> Result<(), Aborted> {
        self.steps += 1;
        if self.steps > 200_000 {
            return Err(Aborted);
        }
        Ok(())
    }

    fn evaluate(&mut self, expr: &Expr, env: &HashMap<String, i128>) -> Result<i128, Aborted> {
        self.spend_step()?;
        match expr {
            Expr::IntLit(value, _) => Ok(i128::from(*value)),
            Expr::Ident(name, _) => env.get(name).copied().ok_or(Aborted),
            Expr::UnaryOp {
                op: UnaryOpKind::Neg,
                operand,
                ..
            } => Ok(-self.evaluate(operand, env)?),
            Expr::UnaryOp {
                op: UnaryOpKind::Not,
                operand,
                ..
            } => Ok(i128::from(self.evaluate(operand, env)? == 0)),
            Expr::Wait(inner, _) => self.evaluate(inner, env),
            Expr::BinOp { op, lhs, rhs, span } => match op {
                BinOpKind::And => {
                    let left = self.evaluate(lhs, env)?;
                    if left == 0 {
                        return Ok(0);
                    }
                    Ok(i128::from(self.evaluate(rhs, env)? != 0))
                }
                BinOpKind::Or => {
                    let left = self.evaluate(lhs, env)?;
                    if left != 0 {
                        return Ok(1);
                    }
                    Ok(i128::from(self.evaluate(rhs, env)? != 0))
                }
                _ => {
                    let left = self.evaluate(lhs, env)?;
                    let right = self.evaluate(rhs, env)?;
                    self.apply(op, left, right, span)
                }
            },
            _ => Err(Aborted),
        }
    }

    fn apply(
        &mut self,
        op: &BinOpKind,
        left: i128,
        right: i128,
        span: &SourceSpan,
    ) -> Result<i128, Aborted> {
        let exact = match op {
            BinOpKind::Add => left + right,
            BinOpKind::Sub => left - right,
            BinOpKind::Mul => left * right,
            BinOpKind::Rem => {
                if right == 0 {
                    return Err(Aborted);
                }
                return Ok(left % right);
            }
            BinOpKind::Lt => return Ok(i128::from(left < right)),
            BinOpKind::LtEq => return Ok(i128::from(left <= right)),
            BinOpKind::Gt => return Ok(i128::from(left > right)),
            BinOpKind::GtEq => return Ok(i128::from(left >= right)),
            BinOpKind::EqEq => return Ok(i128::from(left == right)),
            BinOpKind::NotEq => return Ok(i128::from(left != right)),
            _ => return Err(Aborted),
        };
        let fits = exact >= i128::from(i64::MIN) && exact <= i128::from(i64::MAX);
        if fits {
            return Ok(exact);
        }
        if self.facts.is_proven(span) {
            self.violations.push(format!(
                "operation at {}..{} was proven but {left} {op:?} {right} = {exact}",
                span.start, span.end
            ));
        }
        Err(Aborted)
    }

    fn block(&mut self, block: &Block, env: &mut HashMap<String, i128>) -> Result<Flow, Aborted> {
        for statement in &block.stmts {
            if let Flow::Return(value) = self.statement(statement, env)? {
                return Ok(Flow::Return(value));
            }
        }
        Ok(Flow::Next)
    }

    fn statement(
        &mut self,
        statement: &Stmt,
        env: &mut HashMap<String, i128>,
    ) -> Result<Flow, Aborted> {
        self.spend_step()?;
        match statement {
            Stmt::Let { name, value, .. } => {
                let evaluated = self.evaluate(value, env)?;
                env.insert(name.clone(), evaluated);
                Ok(Flow::Next)
            }
            Stmt::Assign { target, value, .. } => {
                let evaluated = self.evaluate(value, env)?;
                env.insert(target.clone(), evaluated);
                Ok(Flow::Next)
            }
            Stmt::If { cond, body, .. } => {
                if self.evaluate(cond, env)? != 0 {
                    return self.block(body, env);
                }
                Ok(Flow::Next)
            }
            Stmt::While { cond, body, .. } => {
                while self.evaluate(cond, env)? != 0 {
                    if let Flow::Return(value) = self.block(body, env)? {
                        return Ok(Flow::Return(value));
                    }
                }
                Ok(Flow::Next)
            }
            Stmt::For {
                var, iter, body, ..
            } => {
                let Expr::Call(call) = iter else {
                    return Err(Aborted);
                };
                let start = self.evaluate(&call.args[0], env)?;
                let end = self.evaluate(&call.args[1], env)?;
                for value in start..end {
                    env.insert(var.clone(), value);
                    if let Flow::Return(returned) = self.block(body, env)? {
                        return Ok(Flow::Return(returned));
                    }
                }
                Ok(Flow::Next)
            }
            Stmt::Return {
                value: Some(value), ..
            } => Ok(Flow::Return(self.evaluate(value, env)?)),
            _ => Err(Aborted),
        }
    }
}

fn violations_for(program_source: &str) -> Vec<String> {
    let mut db = CompilerDb::default();
    let source = SourceFile::new(&db, "generated.ynz".to_string(), program_source.to_string());
    db.register_source(source);
    let checked = check_query(&db, source);
    assert!(
        !checked.diagnostics.has_errors(),
        "the generated program must type check:\n{program_source}"
    );
    let facts = int_range_query(&db, source);
    let function = checked
        .typed_module
        .module
        .items
        .iter()
        .find_map(|item| match item {
            Item::Function(function) if function.name == "f" => Some(function),
            _ => None,
        })
        .expect("generated program has f");
    let mut found = Vec::new();
    for loop_bound in LOOP_BOUND_SAMPLES {
        for extreme in EXTREME_SAMPLES {
            let mut interpreter = Interpreter {
                facts: &facts,
                violations: Vec::new(),
                steps: 0,
            };
            let mut env = HashMap::new();
            env.insert("n".to_string(), i128::from(loop_bound));
            env.insert("m".to_string(), i128::from(extreme));
            let _ = interpreter.block(&function.body, &mut env);
            found.extend(
                interpreter
                    .violations
                    .into_iter()
                    .map(|violation| format!("n={loop_bound} m={extreme}: {violation}")),
            );
        }
    }
    found
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn high_tier_a_proven_int_operation_never_overflows_on_any_sampled_input(program in program_strategy()) {
        let source = program_text(&program);
        let violations = violations_for(&source);
        prop_assert!(violations.is_empty(), "{violations:?}\n{source}");
    }
}

#[test]
fn high_tier_the_generator_reaches_proofs_so_the_property_is_not_vacuous() {
    let source = "function f(n: Int, m: Int) -> Int {
  let acc: Int = 0
  let i: Int = 0
  while (i < 10) {
    acc = acc + i
    i = i + 1
  }
  return acc
}

function entrypoint() -> Nothing {
  print(f(1, 2).toString())
}
";
    let mut db = CompilerDb::default();
    let file = SourceFile::new(&db, "sanity.ynz".to_string(), source.to_string());
    db.register_source(file);
    let facts = int_range_query(&db, file);
    assert_eq!(
        facts.proven_count(),
        2,
        "acc + i and i + 1 are both provable"
    );
}

#[derive(Clone, Debug)]
struct BoundaryProgram {
    increment: i64,
    start: i64,
    trips: u8,
    step: u8,
    uses_for_loop: bool,
    subtracts: bool,
    condition_guard: &'static str,
}

fn boundary_strategy() -> impl Strategy<Value = BoundaryProgram> {
    let increments = vec![
        3_074_457_345_618_258_602i64,
        1_537_228_672_809_129_301,
        1 << 62,
        1 << 61,
        1 << 40,
        5,
        1,
    ];
    (
        proptest::sample::select(increments),
        proptest::sample::select(vec![
            0i64,
            1,
            -1,
            1 << 62,
            -(1 << 62),
            i64::MAX,
            i64::MIN + 1,
        ]),
        0u8..9,
        1u8..4,
        any::<bool>(),
        any::<bool>(),
        proptest::sample::select(vec![
            "",
            "acc + 2 > 0 and ",
            "acc + 1 > (-5) and ",
            "acc - 2 < 100 and ",
            "acc * 2 > (-3) and ",
            "2 + acc > 0 and ",
        ]),
    )
        .prop_map(
            |(increment, start, trips, step, uses_for_loop, subtracts, condition_guard)| {
                BoundaryProgram {
                    increment,
                    start,
                    trips,
                    step,
                    uses_for_loop,
                    subtracts,
                    condition_guard,
                }
            },
        )
}

fn boundary_text(program: &BoundaryProgram) -> String {
    let start = if program.start < 0 {
        format!("(-{})", program.start.unsigned_abs())
    } else {
        program.start.to_string()
    };
    let operator = if program.subtracts { "-" } else { "+" };
    let loop_text = if program.uses_for_loop {
        format!(
            "  for (k in range(0, {})) {{
    acc = acc {operator} {}
  }}",
            program.trips, program.increment
        )
    } else {
        format!(
            "  let i: Int = 0
  while ({}i < {}) {{
    acc = acc {operator} {}
    i = i + {}
  }}",
            program.condition_guard, program.trips, program.increment, program.step
        )
    };
    format!(
        "function f(n: Int, m: Int) -> Int {{
  let acc: Int = {start}
{loop_text}
  return acc + 1
}}

function entrypoint() -> Nothing {{
  print(f(1, 2).toString())
}}
"
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    #[test]
    fn high_tier_a_counted_accumulator_proof_holds_at_the_edge_of_the_int_range(program in boundary_strategy()) {
        let source = boundary_text(&program);
        let violations = violations_for(&source);
        prop_assert!(violations.is_empty(), "{violations:?}\n{source}");
    }
}
