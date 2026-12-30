mod support;

use support::{at_both_optimization_levels, build_with_arguments, run_built};

const DEFAULT_MODE: &[&str] = &[];
const SEQUENTIAL_MODE: &[&str] = &["--no-auto-parallel"];
const KERNEL_MODE: &[&str] = &["--kernel"];

fn assert_project_prints(
    project: &str,
    build_modes: &[&[&str]],
    expected_stdout: &str,
    no_optimize: bool,
) {
    for arguments in build_modes {
        let built = build_with_arguments(project, no_optimize, arguments);
        let run = run_built(&built);
        assert_eq!(
            run.exit_code, 0,
            "{project} {arguments:?} (no_optimize={no_optimize}) must run clean; stderr:\n{}",
            run.stderr
        );
        assert_eq!(
            run.stdout, expected_stdout,
            "{project} {arguments:?} (no_optimize={no_optimize}): each call must reach the \
             function of its own file"
        );
    }
}

#[test]
fn medium_two_files_each_defining_speak_and_describe_each_call_reaches_its_own_file() {
    at_both_optimization_levels(|no_optimize| {
        assert_project_prints(
            "same_name_function_in_two_files",
            &[DEFAULT_MODE, SEQUENTIAL_MODE, KERNEL_MODE],
            "a speaks, a describes\nb speaks, b describes\n",
            no_optimize,
        );
    });
}

#[test]
fn medium_a_local_speak_and_an_imported_speak_each_call_reaches_its_own_file() {
    at_both_optimization_levels(|no_optimize| {
        assert_project_prints(
            "same_name_function_local_and_imported",
            &[DEFAULT_MODE, SEQUENTIAL_MODE, KERNEL_MODE],
            "entrypoint speaks\na speaks, a describes\nentrypoint speaks\n",
            no_optimize,
        );
    });
}

#[test]
fn medium_two_files_each_defining_a_suspending_speak_each_call_reaches_its_own_file() {
    at_both_optimization_levels(|no_optimize| {
        assert_project_prints(
            "same_name_suspending_function_in_two_files",
            &[DEFAULT_MODE, SEQUENTIAL_MODE],
            "1\n1\n2\n",
            no_optimize,
        );
    });
}

#[test]
fn medium_two_files_each_creating_a_channel_of_the_same_type_each_call_reaches_its_own_file() {
    at_both_optimization_levels(|no_optimize| {
        assert_project_prints(
            "same_channel_type_in_two_files",
            &[DEFAULT_MODE, SEQUENTIAL_MODE],
            "a\nb\n",
            no_optimize,
        );
    });
}

#[test]
fn medium_a_function_symbol_names_its_file_relative_to_the_project_root() {
    let built = build_with_arguments("same_name_function_in_two_files", true, &[]);
    let ir = std::fs::read_to_string(&built.ir).expect("read emitted IR");
    for expected_symbol in ["@\"speak@a.ynz\"(", "@\"speak@b.ynz\"("] {
        assert!(
            ir.lines()
                .any(|line| line.starts_with("define") && line.contains(expected_symbol)),
            "a function symbol must name its file relative to the project root; IR:\n{ir}"
        );
    }
}
