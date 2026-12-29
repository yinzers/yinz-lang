use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::OnceLock,
};

const STAMP_ENV_PREFIX: &str = "cargo:rustc-env=YNZ_RUNTIME_STAMP_TEXT=";
type SourceEdit = (&'static str, fn(&Path));

const EMBEDDING_CRATES: [&str; 2] = ["ynz-driver", "ynz-watch"];

fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn scratch_dir(name: &str) -> PathBuf {
    let dir =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("runtime_archive_stamp_{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn compiled_build_script(crate_name: &'static str) -> PathBuf {
    static COMPILED: OnceLock<Vec<(&'static str, PathBuf)>> = OnceLock::new();
    let compiled = COMPILED.get_or_init(|| {
        let output_dir = scratch_dir("build_scripts");
        ["ynz-runtime", "ynz-driver", "ynz-watch"]
            .into_iter()
            .map(|name| {
                let binary = output_dir.join(name);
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
            .collect()
    });
    compiled
        .iter()
        .find(|(name, _)| *name == crate_name)
        .unwrap()
        .1
        .clone()
}

fn fake_workspace(name: &str) -> PathBuf {
    let root = scratch_dir(name);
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
    root
}

fn run_build_script(root: &Path, crate_name: &'static str, profile: &str) -> Output {
    Command::new(compiled_build_script(crate_name))
        .env("CARGO_PKG_NAME", crate_name)
        .env("CARGO_MANIFEST_DIR", root.join("crates").join(crate_name))
        .env("PROFILE", profile)
        .output()
        .unwrap()
}

fn stamp_text_of_current_sources(root: &Path) -> String {
    let output = run_build_script(root, "ynz-runtime", "debug");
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
    let root = fake_workspace("matching");
    let stamp = stamp_text_of_current_sources(&root);
    write_archive(
        &root,
        "debug",
        &format!("decoy ynz-runtime-source-stamp:{{}} {stamp}"),
    );

    for embedding_crate in EMBEDDING_CRATES {
        let output = run_build_script(&root, embedding_crate, "debug");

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
    for (case, edit) in edits {
        let root = fake_workspace("stale");
        let built_from = stamp_text_of_current_sources(&root);
        write_archive(&root, "debug", &built_from);
        edit(&root);

        for embedding_crate in EMBEDDING_CRATES {
            let output = run_build_script(&root, embedding_crate, "debug");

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
    for (case, contents) in unstamped_archives {
        let root = fake_workspace("unstamped");
        write_archive(&root, "release", contents);

        let output = run_build_script(&root, "ynz-driver", "release");

        assert!(!output.status.success(), "{case}: build must fail");
        assert!(
            stderr_of(&output).contains("`cargo build -p ynz-runtime --release`"),
            "{case}: {}",
            stderr_of(&output)
        );
    }
    let root = fake_workspace("missing");

    let output = run_build_script(&root, "ynz-watch", "debug");

    assert!(!output.status.success());
    assert!(
        stderr_of(&output).contains("`cargo build -p ynz-runtime`"),
        "{}",
        stderr_of(&output)
    );
}
