use ynz_codegen::codegen_query;
use ynz_diagnostics::{Diagnostic, Severity};
use ynz_parser::{CompilerDb, SourceFile};
use ynz_registry::PrimitiveIntrinsicEntry;
use ynz_typeck::builtins::{builtin_method_argument_count, builtin_method_argument_slots};
use ynz_typeck::types::{FixedLength, Type};

const NOT_BUILT_PHRASE: &str = "is not built yet";

struct SanctionedGap {
    receiver: &'static str,
    method: &'static str,
}

const SANCTIONED_GAPS: &[SanctionedGap] = &[
    SanctionedGap {
        receiver: "Array",
        method: "remove",
    },
    SanctionedGap {
        receiver: "Map",
        method: "keys",
    },
    SanctionedGap {
        receiver: "Map",
        method: "values",
    },
    SanctionedGap {
        receiver: "Map",
        method: "entries",
    },
    SanctionedGap {
        receiver: "Map",
        method: "remove",
    },
];

#[derive(Debug)]
enum Verdict {
    Built,
    RefusedAsNotBuilt(Diagnostic),
    Failed(String),
}

fn collection_methods() -> Vec<&'static PrimitiveIntrinsicEntry> {
    ynz_registry::primitive_intrinsics()
        .filter(|entry| matches!(entry.kind, "method" | "method_1arg"))
        .filter(|entry| matches!(entry.receiver_type, Some("Array" | "Fixed" | "Map")))
        .collect()
}

fn receiver_variable(receiver_type: &str) -> &'static str {
    match receiver_type {
        "Array" => "xs",
        "Fixed" => "fx",
        "Map" => "m",
        other => panic!("no probe receiver for `{other}`: extend receiver_variable"),
    }
}

fn probe_receiver_type(receiver_type: &str) -> Type {
    match receiver_type {
        "Array" => Type::BuiltinArray {
            elem: Box::new(Type::Int),
        },
        "Fixed" => Type::BuiltinFixed {
            elem: Box::new(Type::Int),
            size: FixedLength::Unknown,
        },
        "Map" => Type::BuiltinMap {
            key: Box::new(Type::String),
            val: Box::new(Type::Int),
        },
        other => panic!("no probe receiver type for `{other}`: extend probe_receiver_type"),
    }
}

fn argument_from_registry(parameter_type: &str) -> Option<&'static str> {
    if parameter_type.contains("->") {
        return None;
    }
    match parameter_type {
        "T" | "V" | "Int" => Some("1"),
        "K" => Some("`a`"),
        "Array<T>" => Some("xs"),
        "Fixed<T>" => Some("fx"),
        other => {
            panic!("no probe argument for parameter type `{other}`: extend argument_from_registry")
        }
    }
}

fn probe_arguments(entry: &PrimitiveIntrinsicEntry) -> Vec<&'static str> {
    let receiver = probe_receiver_type(
        entry
            .receiver_type
            .expect("collection method has a receiver"),
    );
    let from_registry: Vec<&'static str> = entry
        .param_types
        .iter()
        .filter_map(|parameter_type| argument_from_registry(parameter_type))
        .collect();
    let count = builtin_method_argument_count(&receiver, entry.name).unwrap_or(from_registry.len());
    let slots = builtin_method_argument_slots(&receiver, entry.name);
    (0..count)
        .map(|position| {
            let slot = slots
                .iter()
                .find(|(slot_position, _)| *slot_position == position);
            match slot {
                Some((_, Type::String)) => "`a`",
                Some((_, Type::Int)) => "1",
                Some((_, other)) => {
                    panic!("no probe argument for slot type {other:?}: extend probe_arguments")
                }
                None => from_registry.get(position).copied().unwrap_or("1"),
            }
        })
        .collect()
}

fn probe_source(entry: &PrimitiveIntrinsicEntry) -> String {
    let receiver = receiver_variable(
        entry
            .receiver_type
            .expect("collection method has a receiver"),
    );
    let arguments = probe_arguments(entry);
    format!(
        "function entrypoint() -> Nothing {{\n  \
           let xs: Array<Int> = [3, 1, 2]\n  \
           let fx: Fixed<Int> = [3, 1, 2]\n  \
           let m: Map<String, Int> = {{ `a`: 1 }}\n  \
           {receiver}.{}({})\n\
         }}\n",
        entry.name,
        arguments.join(", ")
    )
}

fn build_in_process(source: &str) -> Verdict {
    let db = CompilerDb::default();
    let source_file = SourceFile::new(&db, "probe.ynz".to_string(), source.to_string());
    let output = codegen_query(&db, source_file);
    let first_error = output
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.severity == Severity::Error);
    match first_error {
        None if output.artifact.object_bytes.is_empty() => {
            Verdict::Failed("codegen produced no object code".to_string())
        }
        None => Verdict::Built,
        Some(diagnostic) if diagnostic.what.contains(NOT_BUILT_PHRASE) => {
            Verdict::RefusedAsNotBuilt(diagnostic.clone())
        }
        Some(diagnostic) => Verdict::Failed(diagnostic.what.clone()),
    }
}

fn is_sanctioned_gap(entry: &PrimitiveIntrinsicEntry) -> bool {
    SANCTIONED_GAPS
        .iter()
        .any(|gap| Some(gap.receiver) == entry.receiver_type && gap.method == entry.name)
}

fn parity_problems(entry: &&'static PrimitiveIntrinsicEntry) -> Vec<String> {
    let entry = *entry;
    let label = format!(
        "{}.{}",
        entry
            .receiver_type
            .expect("collection method has a receiver"),
        entry.name
    );
    let probe = probe_source(entry);
    let verdict = build_in_process(&probe);
    let missing_lowering = |detail: &str| {
        format!(
            "`{label}`: the type checker accepts it but codegen cannot build it ({detail}). \
             Build the lowering for it in codegen, or mark the method not built in \
             registry/features.toml (`built = false`, with `not_built_instead`) so the type \
             checker refuses it with a teaching error. Adding a sanctioned gap here or skipping \
             this test does not count.\nprobe:\n{probe}"
        )
    };
    match (entry.built, is_sanctioned_gap(entry), verdict) {
        (true, false, Verdict::Built) => Vec::new(),
        (true, false, Verdict::Failed(detail)) => vec![missing_lowering(&detail)],
        (true, false, Verdict::RefusedAsNotBuilt(_)) => vec![format!(
            "`{label}` is marked built in the registry but the type checker refuses it as not built"
        )],
        (true, true, Verdict::Failed(_)) => Vec::new(),
        (true, true, Verdict::Built) => vec![format!(
            "`{label}` is in SANCTIONED_GAPS but now builds: delete it from the list"
        )],
        (true, true, Verdict::RefusedAsNotBuilt(_)) | (false, true, _) => vec![format!(
            "`{label}` is in SANCTIONED_GAPS and also marked not built: it belongs in one place, \
             and the registry is the one for a method the type checker refuses"
        )],
        (false, false, Verdict::RefusedAsNotBuilt(_)) => Vec::new(),
        (false, false, Verdict::Built) => vec![format!(
            "`{label}` is marked `built = false` in the registry but codegen builds it: remove \
             `built = false`, `not_built_instead` and `not_built_example` from its entry"
        )],
        (false, false, Verdict::Failed(detail)) => vec![format!(
            "`{label}` is marked not built but the type checker did not refuse it as such: {detail}"
        )],
    }
}

fn teaching_problems(entry: &&'static PrimitiveIntrinsicEntry) -> Vec<String> {
    let entry = *entry;
    if entry.built {
        return Vec::new();
    }
    let label = format!(
        "{}.{}",
        entry
            .receiver_type
            .expect("collection method has a receiver"),
        entry.name
    );
    let Verdict::RefusedAsNotBuilt(diagnostic) = build_in_process(&probe_source(entry)) else {
        return vec![format!("`{label}` is not refused as not built")];
    };
    let mut problems = Vec::new();
    for (slot, text) in [
        ("WHAT", diagnostic.what.as_str()),
        ("WHAT INSTEAD", diagnostic.what_instead.as_str()),
        ("WHY", diagnostic.why.as_str()),
    ] {
        if text.trim().is_empty() {
            problems.push(format!("`{label}`: the {slot} slot is empty"));
        }
    }
    let teaching_text = format!(
        "{}\n{}\n{}",
        diagnostic.what,
        entry.not_built_instead.unwrap_or_default(),
        diagnostic.why
    )
    .to_lowercase();
    for phrase in [
        "compiler bug",
        "not yet lowered",
        "lowered",
        "p4a",
        "p4b",
        "imp-",
    ] {
        if teaching_text.contains(phrase) {
            problems.push(format!(
                "`{label}`: the refusal says `{phrase}`, which tells the reader nothing"
            ));
        }
    }
    let words: Vec<&str> = teaching_text
        .split(|character: char| !character.is_alphanumeric() && character != '-')
        .collect();
    for jargon in ynz_registry::banned_jargon() {
        let banned = jargon.name.to_lowercase();
        let found = if banned.contains(' ') {
            teaching_text.contains(&banned)
        } else {
            words.contains(&banned.as_str())
        };
        if found {
            problems.push(format!(
                "`{label}`: the refusal uses the banned word `{}`; write `{}` instead",
                jargon.name, jargon.replacement
            ));
        }
    }
    problems
}

fn example_problems(entry: &&'static PrimitiveIntrinsicEntry) -> Vec<String> {
    let entry = *entry;
    let Some(example) = entry.not_built_example else {
        return Vec::new();
    };
    let label = format!(
        "{}.{}",
        entry
            .receiver_type
            .expect("collection method has a receiver"),
        entry.name
    );
    let indented: String = example.lines().map(|line| format!("  {line}\n")).collect();
    let program = format!("function entrypoint() -> Nothing {{\n{indented}}}\n");
    match build_in_process(&program) {
        Verdict::Built => Vec::new(),
        Verdict::RefusedAsNotBuilt(_) | Verdict::Failed(_) => vec![format!(
            "`{label}`: the example in its refusal does not build, so the WHAT INSTEAD teaches code that fails:\n{program}"
        )],
    }
}

fn sweep_collection_methods(
    problems_of: fn(&&'static PrimitiveIntrinsicEntry) -> Vec<String>,
) -> Vec<String> {
    let methods = collection_methods();
    let mut problems: Vec<String> = std::thread::scope(|scope| {
        let workers: Vec<_> = methods
            .iter()
            .map(|entry| scope.spawn(move || problems_of(entry)))
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().expect("a probe thread panicked"))
            .collect()
    });
    problems.sort();
    problems
}

#[test]
fn high_a_collection_method_the_type_checker_accepts_has_no_codegen_lowering() {
    let mut problems = sweep_collection_methods(parity_problems);
    for gap in SANCTIONED_GAPS {
        let in_registry = collection_methods()
            .iter()
            .any(|entry| entry.receiver_type == Some(gap.receiver) && entry.name == gap.method);
        if !in_registry {
            problems.push(format!(
                "SANCTIONED_GAPS names `{}.{}`, which the registry does not list: delete it from the list",
                gap.receiver, gap.method
            ));
        }
    }
    assert!(problems.is_empty(), "\n{}\n", problems.join("\n\n"));
}

#[test]
fn medium_a_not_built_refusal_leaves_a_slot_empty_or_names_compiler_internals() {
    let problems = sweep_collection_methods(teaching_problems);
    assert!(problems.is_empty(), "\n{}\n", problems.join("\n"));
}

#[test]
fn medium_a_not_built_refusal_teaches_code_that_does_not_build() {
    let problems = sweep_collection_methods(example_problems);
    assert!(problems.is_empty(), "\n{}\n", problems.join("\n"));
}
