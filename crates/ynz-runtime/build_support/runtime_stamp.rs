use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
    process,
};

const STAMP_PREFIX: &str = "ynz-runtime-source-stamp:";
const STAMP_SUFFIX: char = ';';
const FINGERPRINT_HEX_DIGITS: usize = 16;
const RUNTIME_CRATE_NAME: &str = "ynz-runtime";
const RUNTIME_ARCHIVE_FILE_NAME: &str = "libynz_runtime.a";
const FINGERPRINTED_CRATES: [&str; 3] = [
    "crates/ynz-runtime",
    "crates/ynz-abi",
    "crates/ynz-numerics",
];
const FINGERPRINTED_ENTRIES: [&str; 2] = ["src", "Cargo.toml"];
const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

enum RuntimeArchiveError {
    FileUnreadable {
        path: PathBuf,
        reason: String,
    },
    ArchiveMissing {
        archive_path: PathBuf,
        rebuild_command: String,
    },
    ArchiveUnstamped {
        archive_path: PathBuf,
        expected: String,
        rebuild_command: String,
    },
    ArchiveStale {
        archive_path: PathBuf,
        found: String,
        expected: String,
        rebuild_command: String,
    },
}

impl fmt::Display for RuntimeArchiveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FileUnreadable { path, reason } => write!(
                formatter,
                "cannot read {} while checking the runtime archive ({reason})",
                path.display()
            ),
            Self::ArchiveMissing { archive_path, rebuild_command } => write!(
                formatter,
                "the runtime archive {} does not exist. Build it first with `{rebuild_command}`, then rebuild this crate.",
                archive_path.display()
            ),
            Self::ArchiveUnstamped { archive_path, expected, rebuild_command } => write!(
                formatter,
                "the runtime archive {} carries no source stamp, so it was built before stamps existed. This compiler expects sources {expected}. Rebuild the archive with `{rebuild_command}`, then rebuild this crate.",
                archive_path.display()
            ),
            Self::ArchiveStale { archive_path, found, expected, rebuild_command } => write!(
                formatter,
                "the runtime archive {} was built from different runtime sources (archive stamp {found}, this compiler expects {expected}). Embedding it would link runtime functions whose signatures or layouts no longer match the generated code, and the compiled program could silently misbehave. Rebuild the archive with `{rebuild_command}`, then rebuild this crate.",
                archive_path.display()
            ),
        }
    }
}

fn stamp_text(fingerprint: &str) -> String {
    format!("{STAMP_PREFIX}{fingerprint}{STAMP_SUFFIX}")
}

fn runtime_rebuild_command(profile: &str) -> String {
    if profile == "release" {
        "cargo build -p ynz-runtime --release".to_string()
    } else {
        "cargo build -p ynz-runtime".to_string()
    }
}

fn source_fingerprint(workspace_root: &Path) -> Result<String, RuntimeArchiveError> {
    let mut files = Vec::new();
    for crate_dir in FINGERPRINTED_CRATES {
        for entry in FINGERPRINTED_ENTRIES {
            collect_files(&workspace_root.join(crate_dir).join(entry), &mut files)?;
        }
    }
    files.sort();
    let mut hash = FNV_OFFSET_BASIS;
    for file in &files {
        let relative_path = file.strip_prefix(workspace_root).unwrap_or(file);
        let contents = fs::read(file).map_err(|error| unreadable(file, &error))?;
        hash = feed(
            hash,
            relative_path
                .to_string_lossy()
                .replace('\\', "/")
                .as_bytes(),
        );
        hash = feed(hash, &[0]);
        hash = feed(hash, &(contents.len() as u64).to_le_bytes());
        hash = feed(hash, &contents);
    }
    Ok(format!("{hash:0width$x}", width = FINGERPRINT_HEX_DIGITS))
}

fn find_stamped_fingerprint(archive_bytes: &[u8]) -> Option<String> {
    let prefix = STAMP_PREFIX.as_bytes();
    let stamp_length = prefix.len() + FINGERPRINT_HEX_DIGITS + 1;
    archive_bytes
        .windows(stamp_length)
        .filter(|window| window.starts_with(prefix))
        .find_map(|window| {
            let digits = &window[prefix.len()..prefix.len() + FINGERPRINT_HEX_DIGITS];
            let closed = window[stamp_length - 1] == STAMP_SUFFIX as u8;
            let all_hex = digits
                .iter()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
            (closed && all_hex).then(|| String::from_utf8_lossy(digits).into_owned())
        })
}

fn verify_runtime_archive(
    workspace_root: &Path,
    profile: &str,
) -> Result<PathBuf, RuntimeArchiveError> {
    let archive_path = workspace_root
        .join("target")
        .join(profile)
        .join(RUNTIME_ARCHIVE_FILE_NAME);
    let rebuild_command = runtime_rebuild_command(profile);
    let expected = source_fingerprint(workspace_root)?;
    let archive_bytes = match fs::read(&archive_path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(RuntimeArchiveError::ArchiveMissing {
                archive_path,
                rebuild_command,
            })
        }
        Err(error) => return Err(unreadable(&archive_path, &error)),
    };
    match find_stamped_fingerprint(&archive_bytes) {
        None => Err(RuntimeArchiveError::ArchiveUnstamped {
            archive_path,
            expected,
            rebuild_command,
        }),
        Some(found) if found != expected => Err(RuntimeArchiveError::ArchiveStale {
            archive_path,
            found,
            expected,
            rebuild_command,
        }),
        Some(_) => Ok(archive_path),
    }
}

fn emit_runtime_stamp() {
    let workspace_root = workspace_root_of_build_script();
    let fingerprint =
        source_fingerprint(&workspace_root).unwrap_or_else(|error| fail_build(&error));
    println!(
        "cargo:rustc-env=YNZ_RUNTIME_STAMP_TEXT={}",
        stamp_text(&fingerprint)
    );
    emit_rerun_if_sources_change(&workspace_root);
}

fn emit_verified_runtime_archive() {
    let workspace_root = workspace_root_of_build_script();
    let profile = std::env::var("PROFILE").unwrap_or_else(|_| "debug".to_string());
    let archive_path = verify_runtime_archive(&workspace_root, &profile)
        .unwrap_or_else(|error| fail_build(&error));
    println!("cargo:rustc-env=YNZ_RT_LIB_PATH={}", archive_path.display());
    println!("cargo:rerun-if-changed={}", archive_path.display());
    println!("cargo:rerun-if-env-changed=PROFILE");
    emit_rerun_if_sources_change(&workspace_root);
}

fn emit_rerun_if_sources_change(workspace_root: &Path) {
    for crate_dir in FINGERPRINTED_CRATES {
        for entry in FINGERPRINTED_ENTRIES {
            println!(
                "cargo:rerun-if-changed={}",
                workspace_root.join(crate_dir).join(entry).display()
            );
        }
    }
}

fn workspace_root_of_build_script() -> PathBuf {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| {
        fail_build(&"CARGO_MANIFEST_DIR is not set; run this from a cargo build script")
    });
    let crate_dir = PathBuf::from(manifest_dir);
    crate_dir
        .ancestors()
        .nth(2)
        .unwrap_or_else(|| {
            fail_build(&format!(
                "{} is not two levels below the workspace root",
                crate_dir.display()
            ))
        })
        .to_path_buf()
}

fn fail_build(message: &dyn fmt::Display) -> ! {
    eprintln!("error: {message}");
    process::exit(1)
}

fn collect_files(path: &Path, files: &mut Vec<PathBuf>) -> Result<(), RuntimeArchiveError> {
    let metadata = fs::metadata(path).map_err(|error| unreadable(path, &error))?;
    if metadata.is_file() {
        files.push(path.to_path_buf());
        return Ok(());
    }
    let entries = fs::read_dir(path).map_err(|error| unreadable(path, &error))?;
    for entry in entries {
        let entry = entry.map_err(|error| unreadable(path, &error))?;
        collect_files(&entry.path(), files)?;
    }
    Ok(())
}

fn unreadable(path: &Path, error: &io::Error) -> RuntimeArchiveError {
    RuntimeArchiveError::FileUnreadable {
        path: path.to_path_buf(),
        reason: error.to_string(),
    }
}

fn feed(mut hash: u64, bytes: &[u8]) -> u64 {
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

pub fn emit_runtime_stamp_directives() {
    let building_the_runtime = std::env::var("CARGO_PKG_NAME").as_deref() == Ok(RUNTIME_CRATE_NAME);
    if building_the_runtime {
        emit_runtime_stamp();
    } else {
        emit_verified_runtime_archive();
    }
}
