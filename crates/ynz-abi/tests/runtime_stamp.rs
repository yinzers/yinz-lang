use std::{
    fs,
    path::{Path, PathBuf},
};

use ynz_abi::runtime_stamp::{
    find_stamped_fingerprint, source_fingerprint, stamp_text, verify_runtime_archive,
    RuntimeArchiveError,
};

type WorkspaceEdit = fn(&Path);
type StampCase = (&'static str, &'static [u8], Option<&'static str>);

fn fake_workspace(test_name: &str) -> PathBuf {
    let root =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("runtime_stamp_{test_name}"));
    let _ = fs::remove_dir_all(&root);
    for crate_dir in ["ynz-runtime", "ynz-abi", "ynz-numerics"] {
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

fn write_archive(root: &Path, profile: &str, bytes: &[u8]) {
    let profile_dir = root.join("target").join(profile);
    fs::create_dir_all(&profile_dir).unwrap();
    fs::write(profile_dir.join("libynz_runtime.a"), bytes).unwrap();
}

fn archive_stamped_with(fingerprint: &str) -> Vec<u8> {
    let mut bytes = b"!<arch>\ndecoy ynz-runtime-source-stamp:{}\0".to_vec();
    bytes.extend_from_slice(stamp_text(fingerprint).as_bytes());
    bytes.extend_from_slice(b"\0trailing object bytes");
    bytes
}

#[test]
fn high_silent_miscompile_from_stale_runtime_archive_matching_archive_passes() {
    let root = fake_workspace("matching");
    let fingerprint = source_fingerprint(&root).unwrap();
    write_archive(&root, "debug", &archive_stamped_with(&fingerprint));

    let archive_path = verify_runtime_archive(&root, "debug").unwrap();

    assert_eq!(archive_path, root.join("target/debug/libynz_runtime.a"));
}

#[test]
fn high_silent_miscompile_from_stale_runtime_archive_source_edits_fail_naming_the_rebuild_command()
{
    let edits: [(&str, WorkspaceEdit); 5] = [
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
        let built_from = source_fingerprint(&root).unwrap();
        write_archive(&root, "debug", &archive_stamped_with(&built_from));
        edit(&root);

        let error = verify_runtime_archive(&root, "debug").unwrap_err();

        assert!(
            matches!(error, RuntimeArchiveError::ArchiveStale { .. }),
            "{case}: {error}"
        );
        let message = error.to_string();
        assert!(
            message.contains(&built_from),
            "{case}: names the archive stamp: {message}"
        );
        assert!(
            message.contains("`cargo build -p ynz-runtime`"),
            "{case}: names the command: {message}"
        );
    }
}

#[test]
fn high_silent_miscompile_from_stale_runtime_archive_unstamped_and_missing_archives_fail() {
    let root = fake_workspace("unstamped");
    write_archive(
        &root,
        "release",
        b"!<arch>\nold runtime built before stamps, ynz-runtime-source-stamp:{}",
    );

    let unstamped = verify_runtime_archive(&root, "release").unwrap_err();
    let missing = verify_runtime_archive(&root, "debug").unwrap_err();

    assert!(
        matches!(unstamped, RuntimeArchiveError::ArchiveUnstamped { .. }),
        "{unstamped}"
    );
    assert!(
        unstamped
            .to_string()
            .contains("`cargo build -p ynz-runtime --release`"),
        "{unstamped}"
    );
    assert!(
        matches!(missing, RuntimeArchiveError::ArchiveMissing { .. }),
        "{missing}"
    );
    assert!(
        missing.to_string().contains("`cargo build -p ynz-runtime`"),
        "{missing}"
    );
}

#[test]
fn high_silent_miscompile_from_stale_runtime_archive_only_a_complete_hex_stamp_counts() {
    let cases: [StampCase; 5] = [
        (
            "complete",
            b"xx ynz-runtime-source-stamp:0123456789abcdef; yy",
            Some("0123456789abcdef"),
        ),
        (
            "uppercase hex",
            b"ynz-runtime-source-stamp:0123456789ABCDEF;",
            None,
        ),
        (
            "too short",
            b"ynz-runtime-source-stamp:0123456789abcde;",
            None,
        ),
        (
            "not closed",
            b"ynz-runtime-source-stamp:0123456789abcdef",
            None,
        ),
        (
            "decoy then real",
            b"ynz-runtime-source-stamp:{} ynz-runtime-source-stamp:fedcba9876543210;",
            Some("fedcba9876543210"),
        ),
    ];
    for (case, bytes, expected) in cases {
        assert_eq!(
            find_stamped_fingerprint(bytes).as_deref(),
            expected,
            "{case}"
        );
    }
}
