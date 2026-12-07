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
queued_pattern='^'$ws'\['$ws'0'$ws','$ws'"queued"'$ws'\]'$ws'$'
status_pattern='^'$ws'"outcome=(none|succeeded|failed),runs=([0-9]{1,4})"'$ws'$'
providers=(jev openai)
failures=0
base_wasm="${UPGRADE_BASE_WASM:-}"
env_database="$database"

jev_key="${STDB_DECISION_JEV_API_KEY:-}"
openai_key="${STDB_DECISION_OPENAI_API_KEY:-}"
unset STDB_DECISION_JEV_API_KEY STDB_DECISION_OPENAI_API_KEY STDB_DECISION_LIVE_ENDPOINT_URL

workdir="$(mktemp -d)"
published_dbs=()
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
    spacetime publish -s "$server" --no-config --env-only --replace-env -y "$env_database"
  ) >/dev/null 2>&1
}

clear_env() {
  set_env
}

cleanup() {
  local db status=0
  if [ "$cleaned" -eq 1 ] || [ "${#published_dbs[@]}" -eq 0 ]; then
    return 0
  fi
  for db in "${published_dbs[@]}"; do
    env_database="$db"
    if ! clear_env; then
      echo "WARN  could not remove the values from $db; remove them with: spacetime publish -s $server --no-config --env-only --replace-env -y $db" >&2
      status=1
    fi
  done
  [ "$status" -eq 0 ] && cleaned=1
  return "$status"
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
  local bin_path="${1:-$wasm}"
  if ! cli publish -s "$server" --no-config --bin-path "$bin_path" -y "$env_database" >/dev/null 2>&1; then
    echo "FAIL  publish did not succeed" >&2
    exit 1
  fi
  case " ${published_dbs[*]:-} " in
    *" $env_database "*) ;;
    *) published_dbs+=("$env_database") ;;
  esac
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

queue_open() {
  local provider="$1" tag="$2" max_attempts="$3" output
  output="$(cli call -s "$server" "$env_database" live_queue_open "$(provider_arg "$provider")" "\"$tag\"" "$max_attempts" 2>/dev/null)" || {
    QUEUE_RESULT="unrecognized output"
    return
  }
  QUEUE_RESULT="unrecognized output"
  if [[ "$output" =~ $queued_pattern ]]; then
    QUEUE_RESULT="queued"
  elif [[ "$output" =~ $category_pattern ]]; then
    QUEUE_RESULT="category=${BASH_REMATCH[1]}"
  fi
}

queue_status() {
  local tag="$1" output
  QUEUE_OUTCOME="unrecognized"
  QUEUE_RUNS="?"
  output="$(cli call -s "$server" "$env_database" live_queue_status "\"$tag\"" 2>/dev/null)" || return
  if [[ "$output" =~ $status_pattern ]]; then
    QUEUE_OUTCOME="${BASH_REMATCH[1]}"
    QUEUE_RUNS="${BASH_REMATCH[2]}"
  fi
}

wait_for_outcome() {
  local tag="$1" limit="$2" waited=0
  queue_status "$tag"
  while [ "$QUEUE_OUTCOME" = none ] && [ "$waited" -lt "$limit" ]; do
    sleep 1
    waited=$((waited + 1))
    queue_status "$tag"
  done
  QUEUE_WAITED="$waited"
}

expect_queue_outcome() {
  local provider="$1" tag="$2" expected="$3" limit="$4" label="$5" start
  start="$(now_millis)"
  queue_open "$provider" "$tag" 1
  if [ "$QUEUE_RESULT" != queued ]; then
    PROBE_MILLIS=0
    fail "$label ($provider): expected the request to queue, got $QUEUE_RESULT"
    return
  fi
  wait_for_outcome "$tag" "$limit"
  PROBE_MILLIS=$(($(now_millis) - start))
  sleep 4
  queue_status "$tag"
  if [ "$QUEUE_OUTCOME" = "$expected" ] && [ "$QUEUE_RUNS" = 1 ]; then
    pass "$label ($provider): outcome=$QUEUE_OUTCOME, handler ran $QUEUE_RUNS time"
    return
  fi
  fail "$label ($provider): expected outcome=$expected with one handler run, got outcome=$QUEUE_OUTCOME runs=$QUEUE_RUNS"
}

expect_queue_category() {
  local provider="$1" expected="$2" label="$3"
  queue_open "$provider" "no-key-$provider" 1
  PROBE_MILLIS=0
  if [ "$QUEUE_RESULT" = "category=$expected" ]; then
    pass "$label ($provider): $expected"
    return
  fi
  fail "$label ($provider): expected category=$expected, got $QUEUE_RESULT"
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
  expect_queue_category "$provider" missing-key "queuing without a key fails"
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
  expect_queue_outcome "$provider" "keyed-$provider" succeeded 60 "a queued request is answered"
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
  expect_queue_outcome "$provider" "unreachable-$provider" failed 10 "a queued request fails once, with a 1 second timeout"
done

if [ -n "$base_wasm" ]; then
  echo "== upgrade =="
  env_database="$database-upgrade"
  publish_module "$base_wasm"
  apply_env "fake endpoint" "STDB_DECISION_OPENAI_API_KEY=$fake_key" "STDB_DECISION_LIVE_ENDPOINT_URL=$fake_endpoint"
  queue_open openai upgrade 3
  sleep 3
  queue_status upgrade
  PROBE_MILLIS=0
  if [ "$QUEUE_RESULT" = queued ] && [ "$QUEUE_OUTCOME" = none ]; then
    pass "the base module has a request waiting for its next try"
  else
    fail "the base module did not leave a request waiting: $QUEUE_RESULT, outcome=$QUEUE_OUTCOME"
  fi
  publish_module
  pass "the head module published over the base module's database"
  probe openai predicate
  if [ "$PROBE_RESULT" = category=unreachable ]; then
    pass "the module env survived the upgrade"
  else
    fail "the module env did not survive the upgrade: $PROBE_RESULT"
  fi
  start="$(now_millis)"
  wait_for_outcome upgrade 120
  PROBE_MILLIS=$(($(now_millis) - start))
  if [ "$QUEUE_OUTCOME" = failed ] && [ "$QUEUE_RUNS" = 1 ]; then
    pass "the waiting request completed after the upgrade: outcome=$QUEUE_OUTCOME, handler ran $QUEUE_RUNS time"
  else
    fail "the waiting request did not complete after the upgrade: outcome=$QUEUE_OUTCOME runs=$QUEUE_RUNS"
  fi
fi

echo "== cleanup =="
if ! cleanup; then
  echo "FAIL  could not remove the values from the databases" >&2
  exit 1
fi
echo "removed the values; the database $database is kept, delete it with: spacetime delete -s $server $database"
if [ -n "$base_wasm" ]; then
  echo "the upgrade stage used the database $database-upgrade, delete it with: spacetime delete -s $server $database-upgrade"
fi

if [ "$failures" -gt 0 ]; then
  echo "$failures check(s) failed" >&2
  exit 1
fi
echo "all checks passed"
