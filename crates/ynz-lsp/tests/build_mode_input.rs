// WHY: the IDE keeps one compiler database for the whole session. The build mode is a tracked
// input of that database, so a mode change must reach the next request without a restart.

use lsp_types::{InlayHintLabel, Position, Range};
use ynz_lsp::{
    capabilities::PositionEncoding, inlay_hint::inlay_hint_response, state::ServerState,
};
use ynz_parser::BuildModeFlags;

const TWO_INDEPENDENT_CALLS: &str = "function fib(n: Int) -> Int {\n  if (n < 2) { return n }\n  return fib(n - 1) + fib(n - 2)\n}\nfunction entrypoint() -> Nothing {\n  let a = fib(20)\n  let b = fib(21)\n  print(a)\n  print(b)\n}\n";

fn parallel_group_labels(state: &ServerState, uri: &lsp_types::Url) -> Vec<String> {
    let whole_file = Range {
        start: Position {
            line: 0,
            character: 0,
        },
        end: Position {
            line: 9999,
            character: 0,
        },
    };
    inlay_hint_response(state, uri, whole_file)
        .into_iter()
        .filter_map(|hint| match hint.label {
            InlayHintLabel::String(label) if label.contains("at the same time") => Some(label),
            _ => None,
        })
        .collect()
}

// bug: a build-mode change made while the IDE session is open does not reach the next inlay-hint request, so the editor keeps showing a parallel group the build no longer forms | tier: Medium
#[test]
fn a_build_mode_change_reaches_the_next_inlay_hint_request_without_a_restart() {
    let mut state = ServerState::new(PositionEncoding::Utf8);
    let uri = lsp_types::Url::from_file_path("/tmp/build_mode_input.ynz").expect("valid path");
    state.open_document(uri.clone(), TWO_INDEPENDENT_CALLS.to_string());

    let default_hints = parallel_group_labels(&state, &uri);
    assert!(
        !default_hints.is_empty(),
        "the default build must show the parallel group, or this test proves nothing"
    );

    for mode in [
        BuildModeFlags {
            no_auto_parallel: true,
            kernel: false,
        },
        BuildModeFlags {
            no_auto_parallel: false,
            kernel: true,
        },
    ] {
        state.db.set_build_mode(mode);
        assert_eq!(
            parallel_group_labels(&state, &uri),
            Vec::<String>::new(),
            "{mode:?} forms no group, so the hint must go"
        );
        state.db.set_build_mode(BuildModeFlags::default());
        assert_eq!(parallel_group_labels(&state, &uri), default_hints);
    }
}
