#!/usr/bin/env bash
# Tests for .github/scripts/download-run-artifact.sh against a local server that stalls.
# Run: script/test-download-run-artifact.sh
set -euo pipefail
repo_root="$(git rev-parse --show-toplevel)"
# shellcheck source=script/lib-test.sh
. "${repo_root}/script/lib-test.sh"
# shellcheck source=.github/scripts/download-run-artifact.sh
. "${repo_root}/.github/scripts/download-run-artifact.sh"

scratch="$(mktemp -d)"
server_pid=""
cleanup() {
  if [ -n "${server_pid}" ]; then kill "${server_pid}" 2> /dev/null || true; fi
  rm -rf "${scratch}"
}
trap cleanup EXIT

payload_bytes=200000
cat > "${scratch}/server.mjs" <<'SERVER'
import { createServer } from "node:http";
import { writeFileSync } from "node:fs";
const [portFile, payloadBytes] = process.argv.slice(2);
const payload = Buffer.alloc(Number(payloadBytes), 7);
let requestsToStallFirst = 0;
const server = createServer((request, response) => {
  if (request.url === "/stalls-once" && requestsToStallFirst++ === 0) {
    response.writeHead(200, { "content-length": payload.length });
    response.write(payload.subarray(0, 1000));
    return;
  }
  if (request.url === "/always-stalls") {
    response.writeHead(200, { "content-length": payload.length });
    response.write(payload.subarray(0, 1000));
    return;
  }
  response.writeHead(200, { "content-length": payload.length });
  response.end(payload);
});
server.listen(0, "127.0.0.1", () => writeFileSync(portFile, String(server.address().port)));
SERVER
node "${scratch}/server.mjs" "${scratch}/port" "${payload_bytes}" &
server_pid=$!
for _ in $(seq 1 50); do
  if [ -s "${scratch}/port" ]; then break; fi
  sleep 0.1
done
server_url="http://127.0.0.1:$(cat "${scratch}/port")"

DOWNLOAD_STALL_SECONDS=2
DOWNLOAD_ATTEMPTS=3
resolve_download_url() { echo "${server_url}${served_path}"; }

served_path=/stalls-once
start_seconds="${SECONDS}"
status=0
download_with_retries 1 "${payload_bytes}" "${scratch}/recovered.zip" > "${scratch}/recovered.log" 2>&1 || status=$?
expect_equal "High: a transfer that stalls once is retried and completes" "0 ${payload_bytes}" "${status} $(stat --format %s "${scratch}/recovered.zip")"
expect_output_has "High: the stall is named in the log" "${scratch}/recovered.log" "attempt 1/3: the download stalled"
expect_equal "High: the stalled attempt costs seconds, not the job timeout" "yes" "$(if [ $((SECONDS - start_seconds)) -lt 30 ]; then echo yes; else echo no; fi)"

served_path=/always-stalls
start_seconds="${SECONDS}"
status=0
download_with_retries 1 "${payload_bytes}" "${scratch}/never.zip" > "${scratch}/never.log" 2>&1 || status=$?
expect_equal "High: a download that always stalls fails" "1" "${status}"
expect_output_has "High: the final failure says the download stalled" "${scratch}/never.log" "stalled or failed 3 times"
expect_equal "High: three stalled attempts end within a minute" "yes" "$(if [ $((SECONDS - start_seconds)) -lt 60 ]; then echo yes; else echo no; fi)"

api_get() { echo '{"total_count":0,"artifacts":[]}'; }
GITHUB_RUN_ID=77
status=0
artifact_id_and_size nextest-archive > "${scratch}/missing.log" 2>&1 || status=$?
expect_equal "Medium: a run with no artifact fails instead of looking up 'null'" "1" "${status}"
expect_output_has "Medium: the missing artifact is named in the error" "${scratch}/missing.log" "no unexpired artifact named 'nextest-archive'"

if [ "${failures}" -ne 0 ]; then
  echo "${failures} download test(s) failed"
  exit 1
fi
echo "download tests passed"
