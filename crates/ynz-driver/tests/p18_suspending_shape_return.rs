mod support;

use support::{
    assert_built_balanced_and_asan_clean, at_both_optimization_levels, build_source,
    build_source_no_auto_parallel,
};

fn assert_whole_and_sequential_identical(label: &str, source: &str, expected: &str) {
    at_both_optimization_levels(|no_optimize| {
        let default_build = build_source(source, label, no_optimize);
        assert_built_balanced_and_asan_clean(label, &default_build, expected, no_optimize);
        let sequential_build = build_source_no_auto_parallel(source, label, no_optimize);
        assert_built_balanced_and_asan_clean(label, &sequential_build, expected, no_optimize);
    });
}

macro_rules! suspending_shape_return_high_case {
    ($($case_name:ident, $expected:literal, $source:literal;)+) => { $(
        #[test]
        fn $case_name() {
            assert_whole_and_sequential_identical(stringify!($case_name), $source, $expected);
        }
    )+ };
}

suspending_shape_return_high_case! {
    high_a_suspending_function_returning_a_flat_shape_is_refused_with_its_fields_lost, "ada 36\n", "
shape Person {
  name: String
  age: Int
}

function makePerson() -> Person {
  wait sleep(1)
  let person: Person = { name: `ada`.toUpperCase().toLowerCase(), age: 36 }
  return person
}

function entrypoint() -> Nothing {
  let person = makePerson()
  print(`${person.name} ${person.age}`)
}
";
    high_a_suspending_function_returning_a_shape_that_holds_a_shape_is_refused_with_the_inner_shape_lost, "ada 36 grace 41 2\n", "
shape Person {
  name: String
  age: Int
}

shape Team {
  lead: Person
  deputy: Person
  size: Int
}

function makeTeam() -> Team {
  wait sleep(1)
  let lead: Person = { name: `ada`.toUpperCase().toLowerCase(), age: 36 }
  let deputy: Person = { name: `grace`.toUpperCase().toLowerCase(), age: 41 }
  let team: Team = { lead: lead, deputy: deputy, size: 2 }
  return team
}

function entrypoint() -> Nothing {
  let team = makeTeam()
  print(`${team.lead.name} ${team.lead.age} ${team.deputy.name} ${team.deputy.age} ${team.size}`)
}
";
    high_a_suspending_function_returning_a_shape_with_string_array_and_number_fields_is_refused_or_leaks_them, "q3 3 20 2.5 b\n", "
shape Report {
  title: String
  scores: Array<Int>
  mean: Number
  tags: Array<String>
}

function makeReport() -> Report {
  wait sleep(1)
  let scores: Array<Int> = [10, 20, 30]
  let tags: Array<String> = [`a`.toUpperCase().toLowerCase(), `b`.toUpperCase().toLowerCase()]
  let mean: Number = 2.5
  let report: Report = { title: `q3`.toUpperCase().toLowerCase(), scores: scores, mean: mean, tags: tags }
  return report
}

function entrypoint() -> Nothing {
  let report = makeReport()
  print(`${report.title} ${report.scores.count()} ${report.scores[1].or(-1)} ${report.mean} ${report.tags[1].or(`?`)}`)
}
";
    high_a_suspending_function_returning_a_shape_errors_is_refused_instead_of_returning_the_shape, "ada 36\n", "
shape Person {
  name: String
  age: Int
}

function makePerson() -> Person errors {
  let ready = wait __testFallibleAsync(false)
  let person: Person = { name: `ada`.toUpperCase().toLowerCase(), age: 36 + ready - ready }
  return person
}

function entrypoint() -> Nothing {
  let got = makePerson()
  let fallback: Person = { name: `none`, age: 0 }
  let person = got.or(fallback)
  print(`${person.name} ${person.age}`)
}
";
    high_a_failed_suspending_shape_errors_call_leaks_the_half_built_shape_or_loses_its_error, "none 0\n", "
shape Person {
  name: String
  age: Int
}

function makePerson() -> Person errors {
  let person: Person = { name: `ada`.toUpperCase().toLowerCase(), age: 36 }
  let ready = wait __testFallibleAsync(true)
  let unused = ready + 1
  return person
}

function entrypoint() -> Nothing {
  let got = makePerson()
  let fallback: Person = { name: `none`, age: 0 }
  let person = got.or(fallback)
  print(`${person.name} ${person.age}`)
}
";
    high_a_discarded_suspending_shape_result_leaks_the_shape_s_strings_and_arrays, "done\n", "
shape Report {
  title: String
  tags: Array<String>
}

function makeReport() -> Report {
  wait sleep(1)
  let tags: Array<String> = [`a`.toUpperCase()]
  let report: Report = { title: `q3`.toUpperCase(), tags: tags }
  return report
}

function entrypoint() -> Nothing {
  makeReport()
  print(`done`)
}
";
    high_a_background_task_returning_a_shape_loses_the_shape_on_receive, "ada 36 2\n", "
shape Person {
  name: String
  age: Int
  nicknames: Array<String>
}

function makePerson() -> Person {
  wait sleep(1)
  let nicknames: Array<String> = [`a`.toUpperCase(), `b`.toUpperCase()]
  let person: Person = { name: `ada`.toUpperCase().toLowerCase(), age: 36, nicknames: nicknames }
  return person
}

function entrypoint() -> Nothing {
  let task = background makePerson()
  wait sleep(20)
  let got = task.receive()
  let fallback: Person = { name: `none`, age: 0, nicknames: [] }
  let person = got.or(fallback)
  print(`${person.name} ${person.age} ${person.nicknames.count()}`)
}
";
    high_a_background_task_returning_a_nested_shape_with_a_number_loses_the_inner_shape_or_misaligns_it, "ada 36 1.5 7\n", "
shape Person {
  name: String
  age: Int
}

shape Scored {
  holder: Person
  weight: Number
  rank: Int
}

function makeScored() -> Scored {
  wait sleep(1)
  let holder: Person = { name: `ada`.toUpperCase().toLowerCase(), age: 36 }
  let weight: Number = 1.5
  let scored: Scored = { holder: holder, weight: weight, rank: 7 }
  return scored
}

function entrypoint() -> Nothing {
  let task = background makeScored()
  wait sleep(20)
  let got = task.receive()
  let holder: Person = { name: `none`, age: 0 }
  let zero: Number = 0.0
  let fallback: Scored = { holder: holder, weight: zero, rank: 0 }
  let scored = got.or(fallback)
  print(`${scored.holder.name} ${scored.holder.age} ${scored.weight} ${scored.rank}`)
}
";
    high_an_unreceived_background_shape_result_leaks_the_shape_s_strings_and_arrays, "done\n", "
shape Report {
  title: String
  tags: Array<String>
}

function makeReport() -> Report {
  wait sleep(1)
  let tags: Array<String> = [`a`.toUpperCase()]
  let report: Report = { title: `q3`.toUpperCase(), tags: tags }
  return report
}

function entrypoint() -> Nothing {
  let task = background makeReport()
  wait sleep(20)
  print(`done`)
}
";
    high_a_background_shape_errors_task_returns_its_shape_to_the_parent, "ada 36\n", "
shape Person {
  name: String
  age: Int
}

function makePerson() -> Person errors {
  wait sleep(1)
  let person: Person = { name: `ada`.toUpperCase().toLowerCase(), age: 36 }
  return person
}

function entrypoint() -> Nothing {
  let task = background makePerson()
  wait sleep(20)
  let got = task.receive()
  let fallback: Person = { name: `none`, age: 0 }
  let person = got.or(fallback)
  print(`${person.name} ${person.age}`)
}
";
    high_a_failing_background_shape_errors_task_leaks_the_half_built_shape_or_loses_its_error, "none 0\n", "
shape Person {
  name: String
  age: Int
}

function makePerson() -> Person errors {
  let person: Person = { name: `ada`.toUpperCase().toLowerCase(), age: 36 }
  let ready = wait __testFallibleAsync(true)
  let unused = ready + 1
  return person
}

function entrypoint() -> Nothing {
  let task = background makePerson()
  wait sleep(20)
  let got = task.receive()
  let fallback: Person = { name: `none`, age: 0 }
  let person = got.or(fallback)
  print(`${person.name} ${person.age}`)
}
";
    high_an_unreceived_failing_background_shape_errors_task_leaks_the_half_built_shape, "done\n", "
shape Person {
  name: String
  age: Int
}

function makePerson() -> Person errors {
  let person: Person = { name: `ada`.toUpperCase().toLowerCase(), age: 36 }
  let ready = wait __testFallibleAsync(true)
  let unused = ready + 1
  return person
}

function entrypoint() -> Nothing {
  let task = background makePerson()
  wait sleep(20)
  print(`done`)
}
";
}
