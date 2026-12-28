// WHY: `ynz watch` keeps one compiler database for the whole session and recreates it
// periodically. The build mode is a tracked input of that database: a change must reach the
// next rebuild without a restart, and must survive the periodic recreation.

use std::path::{Path, PathBuf};

use ynz_parser::BuildModeFlags;
use ynz_watch::{
    db::{init_db, RebuildOutcome, WatchDb},
    project::WatchSourceFile,
};

const ENTRY: &str = "/tmp/build_mode_input.ynz";
const CPU_SPAWN_SYMBOL: &[u8] = b"ynz_rt_spawn_blocking_joinable";
const TWO_INDEPENDENT_CALLS: &str = "function fib(n: Int) -> Int {\n  if (n < 2) { return n }\n  return fib(n - 1) + fib(n - 2)\n}\nfunction entrypoint() -> Nothing {\n  let a = fib(20)\n  let b = fib(21)\n  print(a)\n  print(b)\n}\n";

fn spawns_in_next_rebuild(db: &mut WatchDb) -> bool {
    match db.run_codegen(Path::new(ENTRY)) {
        RebuildOutcome::Success { object_bytes, .. } => object_bytes
            .windows(CPU_SPAWN_SYMBOL.len())
            .any(|window| window == CPU_SPAWN_SYMBOL),
        _ => panic!("the program must compile"),
    }
}

// bug: a build-mode change on a running watch session is ignored by the next rebuild, or is lost when the periodic rebuild recreates the database | tier: Medium
#[test]
fn a_build_mode_change_reaches_the_next_rebuild_and_survives_database_recreation() {
    let mut db = init_db(&[WatchSourceFile {
        path: PathBuf::from(ENTRY),
        text: TWO_INDEPENDENT_CALLS.to_string(),
    }]);
    assert!(
        spawns_in_next_rebuild(&mut db),
        "the default build must spawn the group, or this test proves nothing"
    );

    db.set_build_mode(BuildModeFlags {
        no_auto_parallel: false,
        kernel: true,
    });
    assert!(
        !spawns_in_next_rebuild(&mut db),
        "--kernel must stop the group spawning in the same database"
    );

    db.rebuild_db();
    assert!(
        !spawns_in_next_rebuild(&mut db),
        "the recreated database must keep the build mode"
    );

    db.set_build_mode(BuildModeFlags::default());
    assert!(
        spawns_in_next_rebuild(&mut db),
        "clearing the mode must restore the group"
    );
}
