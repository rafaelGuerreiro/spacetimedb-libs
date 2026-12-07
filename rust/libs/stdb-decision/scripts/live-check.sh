#!/usr/bin/env bash
set -u
set +x

database="${1:-stdb-decision-live-check}"
server="${SPACETIME_SERVER:-local}"
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../../.." && pwd)"
wasm="${WASM:-$repo_root/rust/target/wasm32-unknown-unknown/debug/example_decision_live_check.wasm}"
case "$wasm" in
  /* | [A-Za-z]:*) ;;
  *) wasm="$PWD/$wasm" ;;
esac
fake_key="fake-key-for-live-check"
fake_endpoint="https://decisions.invalid/v1/decisions"
cases=(predicate choice score refusal all)
ws='[[:space:]]*'
answers_pattern='^'$ws'\['$ws'0'$ws','$ws'"answers=((predicate|choice|score|refusal)(,(predicate|choice|score|refusal)){0,2})"'$ws'\]'$ws'$'
category_pattern='^'$ws'\['$ws'1'$ws','$ws'"category=(missing-key|rejected|unreachable|rate-limited|provider-error|invalid-request|invalid-response|failed)"'$ws'\]'$ws'$'
providers=(jev openai)
failures=0

jev_key="${STDB_DECISION_JEV_API_KEY:-}"
openai_key="${STDB_DECISION_OPENAI_API_KEY:-}"
unset STDB_DECISION_JEV_API_KEY STDB_DECISION_OPENAI_API_KEY STDB_DECISION_LIVE_ENDPOINT_URL

workdir="$(mktemp -d)"
published=0
cleaned=0

key_name() {
  case "$1" in
    jev) echo STDB_DECISION_JEV_API_KEY ;;
    openai) echo STDB_DECISION_OPENAI_API_KEY ;;
  esac
}

real_key() {
  case "$1" in
    jev) echo "$jev_key" ;;
    openai) echo "$openai_key" ;;
  esac
}

provider_arg() {
  case "$1" in
    jev) echo '{"jev": {}}' ;;
    openai) echo '{"openAi": {}}' ;;
  esac
}

expected_kinds() {
  case "$1" in
    predicate | refusal) echo predicate ;;
    choice) echo choice ;;
    score) echo score ;;
    all) echo predicate,choice,score ;;
  esac
}

cli() {
  (cd "$workdir" && spacetime "$@")
}

set_env() {
  (
    cd "$workdir" || exit 1
    if [ "$#" -gt 0 ]; then
      export "$@"
    fi
    spacetime publish -s "$server" --no-config --env-only --replace-env -y "$database"
  ) >/dev/null 2>&1
}

clear_env() {
  set_env
}

cleanup() {
  if [ "$cleaned" -eq 1 ] || [ "$published" -eq 0 ]; then
    return 0
  fi
  if ! clear_env; then
    echo "WARN  could not remove the values from $database; remove them with: spacetime publish -s $server --no-config --env-only --replace-env -y $database" >&2
    return 1
  fi
  cleaned=1
}

on_exit() {
  local status=$?
  cleanup || status=1
  rm -rf "$workdir"
  exit "$status"
}

trap on_exit EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

publish_module() {
  if ! cli publish -s "$server" --no-config --bin-path "$wasm" -y "$database" >/dev/null 2>&1; then
    echo "FAIL  publish did not succeed" >&2
    exit 1
  fi
  published=1
}

apply_env() {
  local label="$1"
  shift
  if ! set_env "$@"; then
    echo "FAIL  env update ($label) did not succeed" >&2
    exit 1
  fi
}

now_millis() {
  python3 -c 'import time; print(int(time.time() * 1000))' 2>/dev/null || date +%s%3N
}

probe() {
  local provider="$1" case_name="$2" start end output status
  start="$(now_millis)"
  output="$(cli call -s "$server" "$database" live_probe "$(provider_arg "$provider")" "\"$case_name\"" 2>/dev/null)"
  status=$?
  end="$(now_millis)"
  PROBE_MILLIS=$((end - start))
  PROBE_RESULT="unrecognized output (exit $status)"
  if [ "$status" -ne 0 ]; then
    return
  fi
  if [[ "$output" =~ $answers_pattern ]]; then
    PROBE_RESULT="answers=${BASH_REMATCH[1]}"
  elif [[ "$output" =~ $category_pattern ]]; then
    PROBE_RESULT="category=${BASH_REMATCH[1]}"
  fi
}

pass() {
  echo "ok    $1 (${PROBE_MILLIS} ms)"
}

fail() {
  echo "FAIL  $1 (${PROBE_MILLIS} ms)"
  failures=$((failures + 1))
}

expect_category() {
  local provider="$1" expected="$2" label="$3"
  probe "$provider" predicate
  if [ "$PROBE_RESULT" = "category=$expected" ]; then
    pass "$label ($provider): $expected"
    return
  fi
  fail "$label ($provider): expected category=$expected, got $PROBE_RESULT"
}

expect_answers() {
  local provider="$1" case_name="$2" expected
  expected="$(expected_kinds "$case_name")"
  probe "$provider" "$case_name"
  if [ "$PROBE_RESULT" = "answers=$expected" ]; then
    pass "$provider/$case_name: $expected"
    return
  fi
  if [ "$case_name" = refusal ] && [ "$PROBE_RESULT" = answers=refusal ]; then
    pass "$provider/$case_name: refused"
    return
  fi
  if [ "$case_name" = refusal ] && [ "$PROBE_RESULT" = answers=predicate ]; then
    echo "note  refusal ($provider/refusal, ${PROBE_MILLIS} ms): the provider answered instead of refusing"
    return
  fi
  fail "$provider/$case_name: expected answers=$expected, got $PROBE_RESULT"
}

if [ ! -f "$wasm" ]; then
  echo "building the example module (no key needed)"
  (cd "$repo_root" && spacetime build -d -p rust/examples/decision-live-check) >/dev/null || {
    echo "FAIL  build" >&2
    exit 1
  }
fi

echo "== no key =="
publish_module
apply_env "no keys"
for provider in "${providers[@]}"; do
  expect_category "$provider" missing-key "missing key is reported"
done

echo "== real keys =="
for provider in "${providers[@]}"; do
  key="$(real_key "$provider")"
  if [ -z "$key" ]; then
    echo "skip  $provider: $(key_name "$provider") is not set in this shell"
    continue
  fi
  apply_env "$provider key" "$(key_name "$provider")=$key"
  for case_name in "${cases[@]}"; do
    expect_answers "$provider" "$case_name"
  done
  clear_env || {
    echo "FAIL  could not remove the $provider key" >&2
    exit 1
  }
done

echo "== rejected key =="
for provider in "${providers[@]}"; do
  apply_env "fake $provider key" "$(key_name "$provider")=$fake_key"
  expect_category "$provider" rejected "a fake key is rejected with a 4xx status"
done

echo "== unreachable endpoint =="
for provider in "${providers[@]}"; do
  apply_env "fake endpoint" "$(key_name "$provider")=$fake_key" "STDB_DECISION_LIVE_ENDPOINT_URL=$fake_endpoint"
  expect_category "$provider" unreachable "an unreachable endpoint fails the call"
done

echo "== cleanup =="
if ! cleanup; then
  echo "FAIL  could not remove the values from $database" >&2
  exit 1
fi
echo "removed the values; the database $database is kept, delete it with: spacetime delete -s $server $database"

if [ "$failures" -gt 0 ]; then
  echo "$failures check(s) failed" >&2
  exit 1
fi
echo "all checks passed"
