use inkwell::context::Context;
use inkwell::memory_buffer::MemoryBuffer;
use inkwell::module::Module;
use ynz_codegen::budget_local::localize_preempt_budget;

const BUDGET_DECLARATIONS: &str = "@ynz_preempt_budget = weak thread_local global i64 1048576\n\
declare void @opaque()\n\
declare i64 @llvm.smax.i64(i64, i64)\n\
declare i32 @__gxx_personality_v0(...)\n";

fn module_from<'ctx>(context: &'ctx Context, body: &str) -> Module<'ctx> {
    let text = format!("{BUDGET_DECLARATIONS}{body}\0");
    let buffer = MemoryBuffer::create_from_memory_range_copy(text.as_bytes(), "budget_local");
    context
        .create_module_from_ir(buffer)
        .unwrap_or_else(|error| panic!("test IR must parse: {error}\n{text}"))
}

fn function_lines(module: &Module<'_>, name: &str) -> Vec<String> {
    let ir = module.print_to_string().to_string();
    let header = format!("@{name}(");
    let mut lines = ir
        .lines()
        .skip_while(|line| !(line.starts_with("define ") && line.contains(&header)))
        .take_while(|line| *line != "}")
        .map(|line| line.trim().to_string())
        .collect::<Vec<_>>();
    assert!(!lines.is_empty(), "`{name}` must be defined in:\n{ir}");
    lines.remove(0);
    lines.retain(|line| line != "entry:");
    lines
}

fn position_of(lines: &[String], needle: &str) -> usize {
    lines
        .iter()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("expected a line with `{needle}` in:\n{}", lines.join("\n")))
}

fn stores_budget(line: &str) -> bool {
    line.starts_with("store i64") && line.contains("@ynz_preempt_budget")
}

fn loads_budget(line: &str) -> bool {
    line.contains("= load i64") && line.contains("@ynz_preempt_budget")
}

// bug: a ticking function leaves the thread-local stale at a call, return or entry, so another function or the scheduler sees a count that lost this function's ticks | tier: High
#[test]
fn high_ticking_function_publishes_before_and_reloads_after_every_non_intrinsic_call() {
    let context = Context::create();
    let module = module_from(
        &context,
        "define i64 @ticks(i64 %n) {\n\
entry:\n\
  %b = load i64, ptr @ynz_preempt_budget\n\
  %b1 = sub i64 %b, 1\n\
  store i64 %b1, ptr @ynz_preempt_budget\n\
  call void @opaque()\n\
  %m = call i64 @llvm.smax.i64(i64 %n, i64 1)\n\
  ret i64 %m\n\
}\n",
    );
    localize_preempt_budget(&context, &module).expect("the pass must accept a plain function");
    let lines = function_lines(&module, "ticks");

    assert!(
        lines[0].contains("alloca i64"),
        "the copy must be the first instruction, ahead of any stacksave: {lines:?}"
    );
    assert!(
        loads_budget(&lines[1]),
        "the copy must be loaded from the thread-local at entry: {lines:?}"
    );
    let call = position_of(&lines, "call void @opaque()");
    assert!(
        stores_budget(&lines[call - 1]),
        "publish before the call: {lines:?}"
    );
    assert!(
        loads_budget(&lines[call + 1]),
        "reload after the call: {lines:?}"
    );
    let intrinsic = position_of(&lines, "@llvm.smax.i64");
    assert!(
        !stores_budget(&lines[intrinsic - 1]) && !loads_budget(&lines[intrinsic + 1]),
        "an intrinsic never reads the budget, so it gets no publish or reload: {lines:?}"
    );
    let ret = position_of(&lines, "ret i64");
    assert!(
        stores_budget(&lines[ret - 1]),
        "publish before the return: {lines:?}"
    );
    let touches_of_thread_local = lines
        .iter()
        .filter(|line| line.contains("@ynz_preempt_budget"))
        .count();
    assert_eq!(
        touches_of_thread_local, 4,
        "entry reload, publish and reload around the call, publish at the return, and nothing else: {lines:?}"
    );
}

// bug: the pass rewrites a function that never ticks, so its calls pay a publish and reload for nothing | tier: High
#[test]
fn high_function_that_never_references_the_budget_is_left_untouched() {
    let context = Context::create();
    let module = module_from(
        &context,
        "define i64 @quiet(i64 %n) {\nentry:\n  call void @opaque()\n  ret i64 %n\n}\n",
    );
    let before = function_lines(&module, "quiet");
    localize_preempt_budget(&context, &module).expect("the pass must accept a quiet function");
    assert_eq!(function_lines(&module, "quiet"), before);
}

const INVOKE_FUNCTION: &str = "define void @inv(i1 %go) personality ptr @__gxx_personality_v0 {\n\
entry:\n\
  %b = load i64, ptr @ynz_preempt_budget\n\
  %b1 = sub i64 %b, 1\n\
  store i64 %b1, ptr @ynz_preempt_budget\n\
  invoke void @opaque() to label %cont unwind label %pad\n\
cont:\n\
  ret void\n\
pad:\n\
  %lp = landingpad { ptr, i32 } cleanup\n\
  resume { ptr, i32 } %lp\n\
}\n";

// bug: an invoke's normal path or unwind path keeps a stale count, so a callee's ticks are overwritten by the caller's next publish | tier: High
#[test]
fn high_invoke_reloads_on_the_normal_path_and_at_the_unwind_pad() {
    let context = Context::create();
    let module = module_from(&context, INVOKE_FUNCTION);
    localize_preempt_budget(&context, &module).expect("the pass must accept a lone invoke");
    let lines = function_lines(&module, "inv");

    let invoke = position_of(&lines, "invoke void @opaque()");
    assert!(
        stores_budget(&lines[invoke - 1]),
        "publish before the invoke: {lines:?}"
    );
    let normal = position_of(&lines, "cont:");
    assert!(
        loads_budget(&lines[normal + 1]),
        "reload at the start of the normal path: {lines:?}"
    );
    let landing_pad = position_of(&lines, "cleanup");
    assert!(
        loads_budget(&lines[landing_pad + 1]),
        "reload after the landingpad: {lines:?}"
    );
    let resume = position_of(&lines, "resume ");
    assert!(
        stores_budget(&lines[resume - 1]),
        "publish before the unwind leaves the function: {lines:?}"
    );
}

// bug: an invoke whose normal destination has another predecessor gets a reload that overwrites a newer count, and the pass says nothing | tier: High
#[test]
fn high_invoke_normal_destination_with_two_predecessors_is_an_error() {
    let context = Context::create();
    let shared_destination = INVOKE_FUNCTION.replace(
        "invoke void @opaque() to label %cont unwind label %pad\n",
        "br i1 %go, label %cont, label %try\ntry:\ninvoke void @opaque() to label %cont unwind label %pad\n",
    );
    assert_ne!(
        shared_destination, INVOKE_FUNCTION,
        "the test IR must have been rewritten"
    );
    let module = module_from(&context, &shared_destination);
    let error = localize_preempt_budget(&context, &module)
        .expect_err("a shared normal destination must be refused");
    assert!(
        error.contains("2 predecessors") && error.contains("inv"),
        "the error must name the function and the predecessor count: {error}"
    );
}
