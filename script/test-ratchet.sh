#!/usr/bin/env bash
# Tests for script/lib-ratchet.sh and the counting in each script/check-*, then the end-to-end
# run of every check (script/test-checks-end-to-end.sh). Each case names the bug it catches.
# Run: script/test-ratchet.sh
set -euo pipefail
repo_root="$(git rev-parse --show-toplevel)"
# shellcheck source=script/lib-ratchet.sh
. "${repo_root}/script/lib-ratchet.sh"
# shellcheck source=script/lib-test.sh
. "${repo_root}/script/lib-test.sh"
# shellcheck source=script/check-no-rule-bypass
. "${repo_root}/script/check-no-rule-bypass"
# shellcheck source=script/check-stray-markdown
. "${repo_root}/script/check-stray-markdown"
# shellcheck source=script/check-crate-boundaries
. "${repo_root}/script/check-crate-boundaries"
# shellcheck source=script/check-duplicate-code
. "${repo_root}/script/check-duplicate-code"
# shellcheck source=script/check-no-prose-comments
. "${repo_root}/script/check-no-prose-comments"

scratch="$(mktemp -d)"
trap 'rm -rf "${scratch}"' EXIT

write_counts() {
  local counts="$1" file="$2"
  if [ -z "${counts}" ]; then
    : > "${file}"
  else
    printf '%s\n' "${counts}" > "${file}"
  fi
}

compare_status() {
  local baseline="$1" current="$2" report_file="$3" direction="${4:-exact}"
  write_counts "${baseline}" "${scratch}/baseline.txt"
  write_counts "${current}" "${scratch}/current.txt"
  if ratchet_compare "check" "${scratch}/baseline.txt" "${scratch}/current.txt" "fix it" "${direction}" > "${report_file}"; then
    echo pass
  else
    echo fail
  fi
}

# High: a count above its baseline lets new debt in unseen.
expect_equal "grown count fails" "fail" "$(compare_status "2 a.rs" "3 a.rs" "${scratch}/report")"
grep -q '^GREW   a.rs: 3 now, 2 allowed' "${scratch}/report" || { echo "FAIL grown count report"; failures=$((failures + 1)); }

# High: a file missing from the baseline has zero allowed, so a new file with debt fails.
expect_equal "new file fails" "fail" "$(compare_status "2 a.rs" "$(printf '2 a.rs\n1 b.rs')" "${scratch}/report")"
grep -q '^GREW   b.rs: 1 now, 0 allowed' "${scratch}/report" || { echo "FAIL new file report"; failures=$((failures + 1)); }

# High: a count below its baseline must fail, or the freed room lets the debt grow back.
expect_equal "shrunk count fails until the baseline is lowered" "fail" "$(compare_status "2 a.rs" "1 a.rs" "${scratch}/report")"
grep -q '^SHRANK a.rs: 1 now, 2 in the baseline' "${scratch}/report" || { echo "FAIL shrunk count report"; failures=$((failures + 1)); }

# High: a file whose debt is fully removed (absent now) must also demand a lower baseline.
expect_equal "removed file fails until the baseline is lowered" "fail" "$(compare_status "$(printf '2 a.rs\n1 b.rs')" "2 a.rs" "${scratch}/report")"

# High: the base-branch comparison must fail on growth and a new path, and must let a shrink through.
expect_equal "growth-only: grown count fails" "fail" "$(compare_status "2 a.rs" "3 a.rs" "${scratch}/report" growth-only)"
expect_equal "growth-only: new path fails" "fail" "$(compare_status "2 a.rs" "$(printf '2 a.rs\n1 b.rs')" "${scratch}/report" growth-only)"
expect_equal "growth-only: shrunk and removed pass" "pass" "$(compare_status "$(printf '2 a.rs\n1 b.rs')" "1 a.rs" "${scratch}/report" growth-only)"

# High: a baseline at zero debt is an empty file; debt that comes back must still be reported as growth.
expect_equal "empty baseline: a new file fails" "fail" "$(compare_status "" "1 a.rs" "${scratch}/report")"
grep -q '^GREW   a.rs: 1 now, 0 allowed' "${scratch}/report" || { echo "FAIL empty baseline report: expected a GREW line for a.rs, got:"; sed 's/^/    /' "${scratch}/report"; failures=$((failures + 1)); }
expect_equal "empty baseline, growth-only: a new path fails" "fail" "$(compare_status "" "1 a.rs" "${scratch}/report" growth-only)"
expect_equal "empty current against a baseline, growth-only: passes" "pass" "$(compare_status "1 a.rs" "" "${scratch}/report" growth-only)"
expect_equal "both empty pass" "pass" "$(compare_status "" "" "${scratch}/report")"

expect_equal "equal counts pass" "pass" "$(compare_status "$(printf '2 a.rs\n1 b.rs')" "$(printf '2 a.rs\n1 b.rs')" "${scratch}/report")"

# High: the counter must see every way to silence a check and nothing else.
mkdir -p "${scratch}/src"
cat > "${scratch}/src/silenced.rs" <<'RUST'
#![allow(dead_code)]
#[allow(clippy::too_many_arguments)]
#[expect(unused)]
#[ignore]
#[ignore = "reason"]
#[cfg_attr(
    miri,
    ignore = "needs a process"
)]
#[cfg_attr(miri, allow(unused))]
RUST
cat > "${scratch}/src/clean.rs" <<'RUST'
// #[allow(dead_code)] in a comment is not a bypass
/// #[ignore] in a doc comment is not a bypass
#[derive(Debug)]
#[allowed_name]
#[cfg_attr(miri, derive(Debug))]
#[test]
fn works() {}
RUST
counted="$(cd "${scratch}" && printf 'src/silenced.rs\0src/clean.rs\0' | bypass_counts_for_files)"
expect_equal "counter sees all 7 bypass forms and no false positive" "7 src/silenced.rs" "${counted}"

# High: an exemption that matches too much hides a stray file. Only the exact doc patterns pass.
stray="$(printf '%s\n' \
  docs/reference/REF-modules.md docs/internal/implementation/IMP-modules.md docs/README.md \
  docs/guides/coming-from-python.md docs/guides/notes.md docs/guides/sub/coming-from-x.md \
  .claude/rules/golden-rules.md \
  docs/reference/notes.md docs/reference/sub/REF-x.md docs/internal/scratchpad/SCRATCH-a.md NOTES.md \
  | stray_markdown_counts_for_paths)"
expect_equal "only the exact exempt doc patterns pass" "$(printf '1 docs/guides/notes.md\n1 docs/guides/sub/coming-from-x.md\n1 docs/reference/notes.md\n1 docs/reference/sub/REF-x.md\n1 docs/internal/scratchpad/SCRATCH-a.md\n1 NOTES.md')" "${stray}"

# High: prose hidden in a form the counter skips (doc, trailing, block) escapes the ratchet, and a
# counted SAFETY comment or URL string would punish what clippy requires or what is not a comment.
cat > "${scratch}/src/prose.rs" <<'RUST'
//! module doc
/// item doc
// plain comment
fn counted() {
    let value = 1; // trailing comment
    /* block
       comment */
    let url = "https://example.com";
    // SAFETY: the pointer is valid
    //   and this line continues the safety reason
    unsafe { read(value) };
    // not safety, counted
    // rustfmt::skip
    let escaped = 2;
}
RUST
counted_prose="$(cd "${scratch}" && printf 'src/prose.rs\0' | prose_comment_counts_for_files)"
expect_equal "prose forms counted, SAFETY block, directive and URL exempt" "7 src/prose.rs" "${counted_prose}"

# High: only edges between workspace members count; an external crate, or a crate that merely shares a name prefix, must not.
edges="$(printf '%s' '{"packages":[
  {"name":"core","dependencies":[{"name":"serde"}]},
  {"name":"app","dependencies":[{"name":"core"},{"name":"core-extra"},{"name":"serde"}]},
  {"name":"core-extra","dependencies":[{"name":"core"}]}]}' | crate_edges_from_metadata)"
expect_equal "only workspace-member edges are listed" "$(printf '1 app->core\n1 app->core-extra\n1 core-extra->core')" "${edges}"

# High: the baseline number must be the duplicated-line total of jscpd's report, not its percentage or clone count.
duplicated="$(printf '%s' '{"statistics":{"total":{"lines":72773,"clones":159,"duplicatedLines":1757,"percentage":2.41}}}' | duplicated_lines_from_report)"
expect_equal "jscpd report gives the duplicated-line total" "1757 duplicated-lines" "${duplicated}"

end_to_end_status=0
"${repo_root}/script/test-checks-end-to-end.sh" || end_to_end_status=$?
if [ "${end_to_end_status}" -ne 0 ]; then
  failures=$((failures + 1))
fi

if [ "${failures}" -ne 0 ]; then
  echo "${failures} ratchet test(s) failed"
  exit 1
fi
echo "ratchet tests passed"
