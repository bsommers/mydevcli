#!/usr/bin/env bash
# Runs the recipes in docs/examples.md and fails if one stops behaving as written.
# Usage: scripts/examples.sh
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build -q
bin=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')/debug
work=$(mktemp -d)
mock=""
cleanup() {
  [ -n "$mock" ] && kill "$mock" 2>/dev/null
  rm -rf "$work"
}
trap cleanup EXIT

# expect <exit code> <text in output> <command...>
expect() {
  local code=$1 text=$2 out got=0
  shift 2
  printf '\n$ %s\n' "${*#"$bin"/}"
  out=$("$@" 2>&1) || got=$?
  printf '%s\n' "$out"
  [ "$got" = "$code" ] || { echo "expected exit $code, got $got" >&2; exit 1; }
  grep -qF -- "$text" <<<"$out" || { echo "expected output containing: $text" >&2; exit 1; }
}

# start_mock <mcli-mock arguments...>; sets $url
start_mock() {
  [ -n "$mock" ] && kill "$mock" 2>/dev/null
  "$bin/mcli-mock" "$@" >"$work/mock" &
  mock=$!
  for _ in $(seq 50); do
    grep -q listening "$work/mock" && break
    sleep 0.1
  done
  url=http://$(sed -n 's/^listening on //p' "$work/mock")
}

golden=contracts/fixtures/golden

# 1. Where state lives
expect 0 "$work/state/run/mcli.sock" env MCLI_HOME="$work/state" "$bin/mcli" paths
expect 1 "must be an absolute path" env MCLI_HOME=relative "$bin/mcli" paths

# 2. Validate a pack
expect 0 "ok" "$bin/mcli-conformance" validate-pack "$golden/pack"

# 3. Break it: two faults, two findings
cp -R "$golden/pack" "$work/pack"
sed -i.bak -e 's/class: security/class: urgent/' -e 's|fixes/parameterize.yaml|../escape.yaml|' "$work/pack/mcli-pack.yaml"
expect 1 "/rules/0/remediation" "$bin/mcli-conformance" validate-pack "$work/pack"

# 4. Telemetry must not carry source or paths
sed 's/"surface": "claude-code"/"surface": "\/home\/me"/' "$golden/telemetry.json" >"$work/event.json"
expect 1 "/actor/surface" "$bin/mcli-conformance" --json validate-telemetry "$work/event.json"

# 5. A mock registry
start_mock registry
expect 0 '"name":"golden/appsec"' curl -sS "$url/v1/index"

# 6. Fault injection
start_mock mcp-forge --fault error
expect 0 "injected failure" curl -sS "$url/v1/catalog"

printf '\nall examples behaved as documented\n'
