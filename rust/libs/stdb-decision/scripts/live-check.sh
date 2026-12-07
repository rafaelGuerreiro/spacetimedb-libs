#!/usr/bin/env bash
set -u
set +x

database="${1:-stdb-decision-live-check}"
server="${SPACETIME_SERVER:-local}"
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../../.." && pwd)"
wasm="${WASM:-$repo_root/rust/target/wasm32-unknown-unknown/debug/example_decision_live_check.wasm}"
fake_key="fake-key-for-live-check"
fake_endpoint="https://decisions.invalid/v1/decisions"
cases=(predicate choice score refusal all)
providers=(jev openai)
failures=0

key_name() {
  case "$1" in
    jev) echo STDB_DECISION_JEV_API_KEY ;;
    openai) echo STDB_DECISION_OPENAI_API_KEY ;;
  esac
}

provider_arg() {
  case "$1" in
    jev) echo '{"jev": {}}' ;;
    openai) echo '{"openAi": {}}' ;;
  esac
}

has_key() {
  local name
  name="$(key_name "$1")"
  [ -n "${!name:-}" ]
}

publish_module() {
  if ! spacetime publish -s "$server" --bin-path "$wasm" -y "$database" >/dev/null 2>&1; then
    echo "FAIL  publish did not succeed" >&2
    exit 1
  fi
}

apply_env() {
  local label="$1" jev="$2" openai="$3" endpoint="$4"
  local -a sets=() unsets=() flags=()
  local pair name value
  for pair in "STDB_DECISION_JEV_API_KEY=$jev" "STDB_DECISION_OPENAI_API_KEY=$openai"     "STDB_DECISION_LIVE_ENDPOINT_URL=$endpoint"; do
    name="${pair%%=*}"
    value="${pair#*=}"
    case "$value" in
      -) unsets+=("-u" "$name"); flags+=("--unset-env" "$name") ;;
      keep) ;;
      *) sets+=("$name=$value") ;;
    esac
  done
  if ! env "${unsets[@]}" "${sets[@]}" spacetime publish -s "$server" --env-only "${flags[@]}" -y "$database" >/dev/null 2>&1; then
    echo "FAIL  env update ($label) did not succeed" >&2
    exit 1
  fi
}

now_millis() {
  python3 -c 'import time; print(int(time.time() * 1000))' 2>/dev/null || date +%s%3N
}

probe() {
  local provider="$1" case_name="$2" start end output
  start="$(now_millis)"
  output="$(spacetime call -s "$server" "$database" live_probe "$(provider_arg "$provider")" "\"$case_name\"" 2>&1)"
  end="$(now_millis)"
  PROBE_MILLIS=$((end - start))
  PROBE_OUTPUT="$output"
}

expect() {
  local provider="$1" case_name="$2" needle="$3" label="$4"
  probe "$provider" "$case_name"
  if [ -n "$needle" ] && [[ "$PROBE_OUTPUT" != *"$needle"* ]]; then
    echo "FAIL  $label ($provider/$case_name, ${PROBE_MILLIS} ms): expected \"$needle\", got: $PROBE_OUTPUT"
    failures=$((failures + 1))
    return
  fi
  echo "ok    $label ($provider/$case_name, ${PROBE_MILLIS} ms): $PROBE_OUTPUT"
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
apply_env "no keys" - - -
for provider in "${providers[@]}"; do
  expect "$provider" predicate "is not set; set it when you publish" "missing key is reported by name"
done

echo "== real keys =="
for provider in "${providers[@]}"; do
  if ! has_key "$provider"; then
    echo "skip  $provider: $(key_name "$provider") is not set in this shell"
    continue
  fi
  apply_env "$provider key" keep keep -
  for case_name in "${cases[@]}"; do
    probe "$provider" "$case_name"
    if [ "$case_name" = refusal ] && [[ "$PROBE_OUTPUT" != *"=refusal"* ]]; then
      echo "note  refusal ($provider/refusal, ${PROBE_MILLIS} ms): the provider answered instead of refusing: $PROBE_OUTPUT"
      continue
    fi
    if [[ "$PROBE_OUTPUT" == *"E4"* || "$PROBE_OUTPUT" == *"E5"* || "$PROBE_OUTPUT" == *rror* ]]; then
      echo "FAIL  $provider/$case_name (${PROBE_MILLIS} ms): $PROBE_OUTPUT"
      failures=$((failures + 1))
      continue
    fi
    echo "ok    $provider/$case_name (${PROBE_MILLIS} ms): $PROBE_OUTPUT"
  done
done

echo "== rejected key =="
publish_env_only "fake keys" -u STDB_DECISION_LIVE_ENDPOINT_URL \
  STDB_DECISION_JEV_API_KEY="$fake_key" STDB_DECISION_OPENAI_API_KEY="$fake_key"
for provider in "${providers[@]}"; do
  expect "$provider" predicate "returned status 4" "a fake key is rejected with a 4xx status"
done

echo "== unreachable endpoint =="
publish_env_only "fake endpoint" STDB_DECISION_LIVE_ENDPOINT_URL="$fake_endpoint" \
  STDB_DECISION_JEV_API_KEY="$fake_key" STDB_DECISION_OPENAI_API_KEY="$fake_key"
for provider in "${providers[@]}"; do
  expect "$provider" predicate "failed" "an unreachable endpoint fails the call"
done

echo "== cleanup =="
publish_env_only "remove the fake values" -u STDB_DECISION_LIVE_ENDPOINT_URL -u STDB_DECISION_JEV_API_KEY \
  -u STDB_DECISION_OPENAI_API_KEY
echo "removed the fake values; the database $database is kept, delete it with: spacetime delete -s $server $database"

if [ "$failures" -gt 0 ]; then
  echo "$failures check(s) failed" >&2
  exit 1
fi
echo "all checks passed"
