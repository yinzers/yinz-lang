use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

use tempfile::TempDir;

const SECRET_PRINTING_PROGRAM: &str = "function entrypoint() -> Nothing {\n  let key: sensitive String = sensitive(`my-api-key-abc123`)\n  print(key)\n}\n";
const SECRET_TEXT: &str = "my-api-key-abc123";
const HELLO_PROGRAM: &str = "function entrypoint() -> Nothing {\n  print(`hello`)\n}\n";

const DEV_ONLY_ENVIRONMENT_VARIABLES: [&str; 5] = [
    "YNZ_REVEAL_SENSITIVE",
    "YNZ_ALLOC_COUNTER",
    "YNZ_SKIP_RECURSION_DROP",
    "YNZ_WORKER_THREADS",
    "YNZ_SHUTDOWN_TIMEOUT_MS",
];

fn ynz(arguments: &[&str], working_dir: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ynz"))
        .args(arguments)
        .current_dir(working_dir)
        .env("CLICOLOR", "0")
        .output()
        .expect("failed to start ynz")
}

fn program_in_new_dir(source: &str) -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("create temp dir");
    let source_path = dir.path().join("program.ynz");
    std::fs::write(&source_path, source).expect("write program");
    (dir, source_path)
}

fn build(dir: &Path, extra_arguments: &[&str]) -> PathBuf {
    let mut arguments = vec!["build", "program.ynz"];
    arguments.extend_from_slice(extra_arguments);
    let output = ynz(&arguments, dir);
    assert!(
        output.status.success(),
        "build must succeed; stderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    dir.join("program")
}

fn run_program_with_env(binary: &Path, name: &str, value: &str) -> String {
    let output = Command::new(binary)
        .env(name, value)
        .output()
        .expect("failed to start program");
    assert!(output.status.success(), "program must exit 0");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn elf_section_names(elf: &[u8]) -> Vec<String> {
    let read_u16 = |at: usize| u16::from_le_bytes([elf[at], elf[at + 1]]) as usize;
    let read_u32 = |at: usize| u32::from_le_bytes(elf[at..at + 4].try_into().unwrap()) as usize;
    let read_u64 = |at: usize| u64::from_le_bytes(elf[at..at + 8].try_into().unwrap()) as usize;

    let section_table = read_u64(0x28);
    let section_entry_size = read_u16(0x3A);
    let section_count = read_u16(0x3C);
    let names_section_index = read_u16(0x3E);
    let names_section_offset =
        read_u64(section_table + names_section_index * section_entry_size + 0x18);

    (0..section_count)
        .map(|index| {
            let name_start =
                names_section_offset + read_u32(section_table + index * section_entry_size);
            let name_length = elf[name_start..]
                .iter()
                .position(|&byte| byte == 0)
                .unwrap();
            String::from_utf8_lossy(&elf[name_start..name_start + name_length]).into_owned()
        })
        .collect()
}

fn contains_bytes(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

#[test]
fn high_release_program_prints_secret_when_reveal_env_var_is_set() {
    let (dir, _) = program_in_new_dir(SECRET_PRINTING_PROGRAM);

    let release_binary = build(dir.path(), &["--release"]);
    let release_output = run_program_with_env(&release_binary, "YNZ_REVEAL_SENSITIVE", "1");

    assert!(
        !release_output.contains(SECRET_TEXT),
        "a release program must ignore YNZ_REVEAL_SENSITIVE; printed: {release_output:?}"
    );
    assert!(release_output.contains("[REDACTED]"));

    let normal_binary = build(dir.path(), &[]);
    let normal_output = run_program_with_env(&normal_binary, "YNZ_REVEAL_SENSITIVE", "1");
    assert!(
        normal_output.contains(SECRET_TEXT),
        "control: a normal program still honours YNZ_REVEAL_SENSITIVE; printed: {normal_output:?}"
    );
}

#[test]
fn high_release_program_holds_no_dev_only_env_var_name() {
    let (dir, _) = program_in_new_dir(SECRET_PRINTING_PROGRAM);

    let release_bytes = std::fs::read(build(dir.path(), &["--release"])).expect("read binary");
    let normal_bytes = std::fs::read(build(dir.path(), &[])).expect("read binary");

    for name in DEV_ONLY_ENVIRONMENT_VARIABLES {
        assert!(
            contains_bytes(&normal_bytes, name),
            "control: a normal program reads {name}"
        );
        assert!(
            !contains_bytes(&release_bytes, name),
            "a release program must not contain {name} at all"
        );
    }
}

#[test]
fn medium_release_program_has_no_debug_information_or_symbol_table() {
    let (dir, _) = program_in_new_dir(HELLO_PROGRAM);

    let release_bytes = std::fs::read(build(dir.path(), &["--release"])).expect("read binary");
    let normal_bytes = std::fs::read(build(dir.path(), &[])).expect("read binary");

    let release_sections = elf_section_names(&release_bytes);
    let normal_sections = elf_section_names(&normal_bytes);
    for section in [".debug_info", ".symtab"] {
        assert!(
            normal_sections.iter().any(|name| name == section),
            "control: a normal program has {section}; sections: {normal_sections:?}"
        );
        assert!(
            !release_sections.iter().any(|name| name == section),
            "a release program must not have {section}; sections: {release_sections:?}"
        );
    }
}

#[test]
fn medium_release_build_ignores_compiler_env_vars_that_change_the_output() {
    let (dir, _) = program_in_new_dir(HELLO_PROGRAM);

    let plain = std::fs::read(build(dir.path(), &["--release"])).expect("read binary");

    let build_with_env_vars = |extra_arguments: &[&str]| {
        let mut arguments = vec!["build", "program.ynz"];
        arguments.extend_from_slice(extra_arguments);
        let output = Command::new(env!("CARGO_BIN_EXE_ynz"))
            .args(&arguments)
            .current_dir(dir.path())
            .env("YNZ_NO_OPTIMIZE", "1")
            .env("YNZ_OPT_FORCE", "o0")
            .output()
            .expect("failed to start ynz");
        assert!(output.status.success());
        std::fs::read(dir.path().join("program")).expect("read binary")
    };

    assert!(
        plain == build_with_env_vars(&["--release"]),
        "YNZ_NO_OPTIMIZE and YNZ_OPT_FORCE must not change a release build"
    );
    let normal_plain = std::fs::read(build(dir.path(), &[])).expect("read binary");
    assert!(
        normal_plain != build_with_env_vars(&[]),
        "control: these variables do change a normal build"
    );
}

#[test]
fn medium_run_release_runs_the_program() {
    let (dir, _) = program_in_new_dir(HELLO_PROGRAM);

    let output = ynz(&["run", "program.ynz", "--release"], dir.path());

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "hello");
}

macro_rules! refused_with_release_cases {
    ($($test_name:ident => $subcommand:literal, $flag:literal;)+) => {
        $(
            #[test]
            fn $test_name() {
                let (dir, _) = program_in_new_dir(HELLO_PROGRAM);

                let output = ynz(&[$subcommand, "program.ynz", "--release", $flag], dir.path());

                let stderr = String::from_utf8_lossy(&output.stderr);
                assert_eq!(output.status.code(), Some(2), "stderr:\n{stderr}");
                assert!(stderr.contains(concat!("`", $flag, "` cannot be used together with `--release`")), "stderr:\n{stderr}");
                assert!(stderr.contains("What to do instead:"), "stderr:\n{stderr}");
                assert!(stderr.contains("Why:"), "stderr:\n{stderr}");
                assert!(!dir.path().join("program").exists(), "no program may be built");
            }
        )+
    };
}

refused_with_release_cases! {
    high_release_refuses_reveal_sensitive_so_a_secret_cannot_be_asked_for => "run", "--reveal-sensitive";
    medium_release_refuses_emit_ir_on_build => "build", "--emit-ir";
    medium_release_refuses_emit_ir_on_run => "run", "--emit-ir";
    medium_release_refuses_no_optimize => "build", "--no-optimize";
    medium_release_refuses_no_auto_parallel_on_build => "build", "--no-auto-parallel";
    medium_release_refuses_no_auto_parallel_on_run => "run", "--no-auto-parallel";
}

#[test]
fn medium_release_names_every_refused_flag_at_once() {
    let (dir, _) = program_in_new_dir(HELLO_PROGRAM);

    let output = ynz(
        &[
            "run",
            "program.ynz",
            "--release",
            "--reveal-sensitive",
            "--emit-ir",
        ],
        dir.path(),
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("`--reveal-sensitive` cannot be used"),
        "stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("`--emit-ir` cannot be used"),
        "stderr:\n{stderr}"
    );
}
