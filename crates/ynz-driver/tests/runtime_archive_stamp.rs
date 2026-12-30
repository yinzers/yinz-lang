use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use tempfile::TempDir;

const STAMP_ENV_PREFIX: &str = "cargo:rustc-env=YNZ_RUNTIME_STAMP_TEXT=";
type SourceEdit = (&'static str, fn(&Path));

const EMBEDDING_CRATES: [&str; 2] = ["ynz-driver", "ynz-watch"];

fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn scratch_dir() -> TempDir {
    let scratch_parent = Path::new(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(scratch_parent).unwrap();
    tempfile::Builder::new()
        .prefix("runtime_archive_stamp_")
        .tempdir_in(scratch_parent)
        .unwrap()
}

struct BuildScripts {
    _output_dir: TempDir,
    binaries: Vec<(&'static str, PathBuf)>,
}

impl BuildScripts {
    fn compile() -> Self {
        let output_dir = scratch_dir();
        let binaries = ["ynz-runtime", "ynz-driver", "ynz-watch"]
            .into_iter()
            .map(|name| {
                let binary = output_dir.path().join(name);
                let status = Command::new("rustc")
                    .args([
                        "--edition",
                        "2021",
                        "--crate-name",
                        "build_script_under_test",
                    ])
                    .arg("-o")
                    .arg(&binary)
                    .arg(crates_dir().join(name).join("build.rs"))
                    .status()
                    .unwrap();
                assert!(status.success(), "{name}/build.rs compiles");
                (name, binary)
            })
            .collect();
        Self {
            _output_dir: output_dir,
            binaries,
        }
    }

    fn binary_of(&self, crate_name: &'static str) -> &Path {
        &self
            .binaries
            .iter()
            .find(|(name, _)| *name == crate_name)
            .unwrap()
            .1
    }
}

fn fake_workspace() -> TempDir {
    let scratch = scratch_dir();
    let root = scratch.path();
    for crate_dir in [
        "ynz-runtime",
        "ynz-abi",
        "ynz-numerics",
        "ynz-driver",
        "ynz-watch",
    ] {
        let crate_root = root.join("crates").join(crate_dir);
        fs::create_dir_all(crate_root.join("src/nested")).unwrap();
        fs::write(
            crate_root.join("Cargo.toml"),
            format!("[package]\nname = \"{crate_dir}\"\n"),
        )
        .unwrap();
        fs::write(crate_root.join("src/lib.rs"), "pub fn entry() {}\n").unwrap();
        fs::write(
            crate_root.join("src/nested/inner.rs"),
            "pub fn inner() {}\n",
        )
        .unwrap();
    }
    scratch
}

fn run_build_script(
    scripts: &BuildScripts,
    root: &Path,
    crate_name: &'static str,
    profile: &str,
) -> Output {
    Command::new(scripts.binary_of(crate_name))
        .env("CARGO_PKG_NAME", crate_name)
        .env("CARGO_MANIFEST_DIR", root.join("crates").join(crate_name))
        .env("PROFILE", profile)
        .output()
        .unwrap()
}

fn stamp_text_of_current_sources(scripts: &BuildScripts, root: &Path) -> String {
    let output = run_build_script(scripts, root, "ynz-runtime", "debug");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix(STAMP_ENV_PREFIX).map(str::to_owned))
        .expect("the runtime build script prints its stamp")
}

fn write_archive(root: &Path, profile: &str, contents: &str) {
    let profile_dir = root.join("target").join(profile);
    fs::create_dir_all(&profile_dir).unwrap();
    fs::write(
        profile_dir.join("libynz_runtime.a"),
        format!("!<arch>\n{contents}\0trailing object bytes"),
    )
    .unwrap();
}

fn stderr_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn high_silent_miscompile_from_stale_runtime_archive_matching_archive_passes() {
    let scripts = BuildScripts::compile();
    let workspace = fake_workspace();
    let root = workspace.path();
    let stamp = stamp_text_of_current_sources(&scripts, root);
    write_archive(
        root,
        "debug",
        &format!("decoy ynz-runtime-source-stamp:{{}} {stamp}"),
    );

    for embedding_crate in EMBEDDING_CRATES {
        let output = run_build_script(&scripts, root, embedding_crate, "debug");

        assert!(
            output.status.success(),
            "{embedding_crate}: {}",
            stderr_of(&output)
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(
            stdout.contains("cargo:rustc-env=YNZ_RT_LIB_PATH="),
            "{embedding_crate}: {stdout}"
        );
    }
}

#[test]
fn high_silent_miscompile_from_stale_runtime_archive_source_edits_fail_naming_the_rebuild_command()
{
    let edits: [SourceEdit; 5] = [
        ("runtime source edited", |root| {
            fs::write(
                root.join("crates/ynz-runtime/src/lib.rs"),
                "pub fn entry(extra: i64) {}\n",
            )
            .unwrap();
        }),
        ("nested runtime source edited", |root| {
            fs::write(
                root.join("crates/ynz-runtime/src/nested/inner.rs"),
                "pub fn inner2() {}\n",
            )
            .unwrap();
        }),
        ("runtime source added", |root| {
            fs::write(root.join("crates/ynz-runtime/src/added.rs"), "").unwrap();
        }),
        ("shared abi crate edited", |root| {
            fs::write(
                root.join("crates/ynz-abi/src/lib.rs"),
                "pub const HEADER: u64 = 16;\n",
            )
            .unwrap();
        }),
        ("numerics crate manifest edited", |root| {
            fs::write(
                root.join("crates/ynz-numerics/Cargo.toml"),
                "[package]\nname = \"other\"\n",
            )
            .unwrap();
        }),
    ];
    let scripts = BuildScripts::compile();
    for (case, edit) in edits {
        let workspace = fake_workspace();
        let root = workspace.path();
        let built_from = stamp_text_of_current_sources(&scripts, root);
        write_archive(root, "debug", &built_from);
        edit(root);

        for embedding_crate in EMBEDDING_CRATES {
            let output = run_build_script(&scripts, root, embedding_crate, "debug");

            assert!(
                !output.status.success(),
                "{case} in {embedding_crate}: build must fail"
            );
            let message = stderr_of(&output);
            let built_from_fingerprint = built_from
                .trim_start_matches("ynz-runtime-source-stamp:")
                .trim_end_matches(';');
            assert!(
                message.contains(built_from_fingerprint),
                "{case}: names the archive stamp: {message}"
            );
            assert!(
                message.contains("`cargo build -p ynz-runtime`"),
                "{case}: names the command: {message}"
            );
        }
    }
}

#[test]
fn high_silent_miscompile_from_stale_runtime_archive_unstamped_and_missing_archives_fail() {
    let unstamped_archives = [
        (
            "no stamp at all",
            "old runtime built before stamps, ynz-runtime-source-stamp:{}",
        ),
        (
            "uppercase hex",
            "ynz-runtime-source-stamp:0123456789ABCDEF;",
        ),
        ("too short", "ynz-runtime-source-stamp:0123456789abcde;"),
        ("not closed", "ynz-runtime-source-stamp:0123456789abcdef"),
    ];
    let scripts = BuildScripts::compile();
    for (case, contents) in unstamped_archives {
        let workspace = fake_workspace();
        let root = workspace.path();
        write_archive(root, "release", contents);

        let output = run_build_script(&scripts, root, "ynz-driver", "release");

        assert!(!output.status.success(), "{case}: build must fail");
        assert!(
            stderr_of(&output).contains("`cargo build -p ynz-runtime --release`"),
            "{case}: {}",
            stderr_of(&output)
        );
    }
    let workspace = fake_workspace();

    let output = run_build_script(&scripts, workspace.path(), "ynz-watch", "debug");

    assert!(!output.status.success());
    assert!(
        stderr_of(&output).contains("`cargo build -p ynz-runtime`"),
        "{}",
        stderr_of(&output)
    );
}
