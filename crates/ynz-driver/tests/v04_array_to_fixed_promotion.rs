mod support;

use support::{
    assert_source_balanced_and_asan_clean, build_source, ir_allocas_outside_entry, ir_call_count,
};

const NEVER_GROWN_PROGRAM: &str = "function entrypoint() -> Nothing {
  let nums: Array<Int> = [1, 2, 3]
  print(nums[2].or(0))
}
";

const MIXED_USES_PROGRAM: &str = "function entrypoint() -> Nothing {
  let ints: Array<Int> = [4, 5, 6]
  ints[1] = 50
  ints.set(2, 60)
  let total: Int = 0
  for (n in ints) {
    total = total + n
  }
  print(total)
  print(ints.count())
  print(ints.first().or(-1))
  print(ints.last().or(-1))
  print(ints[9].or(-1))
  let floats: Array<Float> = [1.5, 2.5]
  print(floats[1].or(0.0))
  let flags: Array<Boolean> = [true, false, true]
  print(flags[1].or(true))
  print(flags.count())
  let turn: Int = 0
  while (turn < 3) {
    let inner: Array<Int> = [turn, turn + 1, turn + 2]
    print(inner[2].or(-1))
    turn = turn + 1
  }
  let grown: Array<Int> = [1]
  grown.add(2)
  print(grown.count())
}
";

const MIXED_USES_OUTPUT: &str = "114\n3\n4\n60\n-1\n2.5\nfalse\n3\n2\n3\n4\n2\n";

fn array_constructions_in_ir(program: &str, label: &str) -> usize {
    let built = build_source(program, label, true);
    let ir = std::fs::read_to_string(&built.ir).expect("read the emitted IR");
    ir_call_count(&ir, "ynz_array_new") + ir_call_count(&ir, "ynz_array_new_sized")
}

#[test]
fn medium_never_grown_array_literal_is_a_stack_block_not_heap_pushes() {
    let built = build_source(NEVER_GROWN_PROGRAM, "never_grown_array", true);
    let ir = std::fs::read_to_string(&built.ir).expect("read the emitted IR");
    assert!(
        ir.contains("alloca [3 x i64]"),
        "a never-grown `Array<Int>` of 3 must be one `[3 x i64]` stack block"
    );
    assert_eq!(ir_call_count(&ir, "ynz_array_push"), 0, "no heap pushes");
    assert_eq!(ir_call_count(&ir, "ynz_array_new"), 0, "no heap array");
    assert!(
        ir_allocas_outside_entry(&ir).is_empty(),
        "the promoted block must not grow the stack outside the entry block: {:?}",
        ir_allocas_outside_entry(&ir)
    );
}

#[test]
fn medium_promoted_arrays_print_the_unpromoted_output_with_alloc_free_parity_and_asan_clean() {
    assert_source_balanced_and_asan_clean(
        "array_to_fixed_mixed_uses",
        MIXED_USES_PROGRAM,
        MIXED_USES_OUTPUT,
    );
}

macro_rules! array_kept_as_array_cases {
    ($($case_name:ident => $program:literal;)+) => { $(
        #[test]
        fn $case_name() {
            assert!(
                array_constructions_in_ir($program, stringify!($case_name)) > 0,
                "this array is grown or escapes where a `Fixed` list cannot follow, so it must stay a heap `Array`"
            );
        }
    )+ };
}

array_kept_as_array_cases! {
    medium_array_that_grows_is_not_promoted => "function entrypoint() -> Nothing {
  let nums: Array<Int> = [1, 2, 3]
  nums.add(4)
  print(nums.count())
}
";
    medium_array_passed_to_an_array_parameter_is_not_promoted => "function total(share xs: Array<Int>) -> Int {
  return xs.count()
}

function entrypoint() -> Nothing {
  let nums: Array<Int> = [1, 2, 3]
  print(total(nums))
}
";
    medium_array_returned_from_its_function_is_not_promoted => "function make() -> Array<Int> {
  let nums: Array<Int> = [1, 2, 3]
  return nums
}

function entrypoint() -> Nothing {
  let made: Array<Int> = make()
  print(made.count())
}
";
    medium_array_copied_into_another_binding_is_not_promoted => "function entrypoint() -> Nothing {
  let nums: Array<Int> = [1, 2, 3]
  let same: Array<Int> = nums
  print(same.count())
}
";
}
