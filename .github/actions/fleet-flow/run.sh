#!/usr/bin/env bash
set -euo pipefail
umask 077
export -n CONTROL_TOKEN WRITER_TOKEN FLEET_ORIGIN
unset TETHER_HUB_API_TOKEN TETHER_HUB_RUN_TOKEN TETHER_HUB_URL

fail() { printf 'Fleet: %s\n' "$1" >&2; exit 2; }
doctor='Run tether-fleet doctor hub --hub <hub> from a machine on the same network to find out why.'
# What to do about a failed request, chosen from the client's own words in its private log and
# report. Only these fixed sentences reach the job log: never those files, the hub's address or
# a token. Usage: remedy <input> <otherwise> <file>...
remedy() {
  local input=$1 otherwise=$2 found
  shift 2
  # Hub reporting problems are judged from the report's reporting field, not from here.
  found=$(cat "$@" 2>/dev/null | grep -v 'hub reporting failed' || true)
  case "$found" in
    *'did not accept the token'*)
      echo "The hub did not accept the $input input: it is wrong, expired or revoked. Create a new token in the hub's Settings > Tokens and update the secret." ;;
    *'is not allowed to do this'*)
      echo "The $input input is not allowed to do this. control-token needs a Device control token and writer-token a Build write token (the hub's Settings > Tokens)." ;;
    *'certificate authority'*)
      echo "The runner does not trust the certificate authority that signed the hub's certificate. Add its root certificate to the runner's system trust store, or give the hub a publicly trusted certificate." ;;
    *'has expired'*|*'is not valid yet'*)
      echo "The hub's certificate has expired or is not valid yet. Renew it on the hub or the proxy in front of it." ;;
    *'is not issued for'*)
      echo "The hub's certificate does not cover the host name in the hub input. Use the name on the certificate." ;;
    *'Cannot reach'*|*'did not answer within'*)
      echo "The runner cannot reach the hub. Check the hub input, the port and the runner's network." ;;
    *'out of disk space'*)
      echo "The hub is out of disk space. Free some on the hub's machine." ;;
    *'a proxy in front of it failed'*)
      echo "The hub or a proxy in front of it failed. Check the hub's log." ;;
    *) echo "$otherwise" ;;
  esac
}
positive() { [[ $1 =~ ^[1-9][0-9]{0,17}$ ]]; }
https_origin() {
  local pattern='^https://([a-zA-Z0-9.-]+|\[[a-fA-F0-9:.]+\])(:([0-9]{1,5}))?/?$'
  [[ $1 =~ $pattern ]] || return 1
  local port=${BASH_REMATCH[3]:-443}
  (( 10#$port > 0 && 10#$port <= 65535 ))
}

[[ -n $CONTROL_TOKEN && -n $WRITER_TOKEN && $CONTROL_TOKEN != "$WRITER_TOKEN" && -n $FLEET_ORIGIN ]] || fail 'Supply a hub and separate control and writer tokens.'
[[ $PARALLEL =~ ^([1-9]|1[0-6])$ ]] || fail 'parallel must be 1 through 16.'
# Validate worker requirements before uploading or selecting a build.
policy=${WORKER_POLICY-any}
queue=${QUEUE_SECONDS-0}
case "$policy" in
  any|agents_only|single_use) ;;
  *) fail 'worker-policy must be any, agents_only or single_use.' ;;
esac
[[ $queue =~ ^(0|[1-9][0-9]?|[12][0-9]{2}|300)$ ]] || fail 'queue-seconds must be 0 through 300.'
[[ $RETRIES =~ ^[0-3]$ ]] || fail 'retries must be 0 through 3.'
require_report=${REQUIRE_REPORT-false}
[[ $require_report == true || $require_report == false ]] || fail 'require-report must be true or false.'
[[ -z $APP_ID ]] || positive "$APP_ID" || fail 'Invalid app-id.'
[[ -n $FLOWS && -e $FLOWS && ! -L $FLOWS ]] || fail 'Choose a flow file or directory.'
[[ -z $DASHBOARD_ORIGIN ]] || https_origin "$DASHBOARD_ORIGIN" || fail 'dashboard-origin requires an HTTPS origin.'
workflow_url=''
case "${LINK_WORKFLOW-false}" in
  true)
    https_origin "${GITHUB_SERVER_URL-}" && positive "${GITHUB_RUN_ID-}" &&
      [[ ${GITHUB_REPOSITORY-} =~ ^[A-Za-z0-9-]+/[A-Za-z0-9_.-]+$ && $GITHUB_REPOSITORY != */. && $GITHUB_REPOSITORY != */.. ]] ||
      fail 'Cannot link the workflow. Check the GitHub server, repository and run ID.'
    workflow_url="${GITHUB_SERVER_URL%/}/$GITHUB_REPOSITORY/actions/runs/$GITHUB_RUN_ID" ;;
  false) ;;
  *) fail 'link-workflow must be true or false.' ;;
esac

if [[ -n $UPLOAD ]]; then
  [[ -z $BUILD && -z $PLATFORM ]] || fail 'Do not combine upload with build or platform.'
  [[ -f $UPLOAD && ! -L $UPLOAD ]] || fail 'Choose a regular build archive.'
elif [[ $BUILD == latest ]]; then
  [[ -n $APP_ID && ($PLATFORM == ios || $PLATFORM == android) ]] || fail 'latest needs app-id and platform (ios or android).'
else
  [[ -z $APP_ID && -z $LABEL && -z $PLATFORM ]] || fail 'A build ID cannot be combined with selection filters.'
  positive "$BUILD" || fail 'Expected an upload, latest or a positive build ID.'
fi
# The action checks its inputs with `run.sh check` before it builds the client.
[[ ${1-} != check ]] || exit 0

folder=$(mktemp -d "$RUNNER_TEMP/fleet-results.XXXXXXXX")
report="$folder/results.json"
xml="$folder/results.xml"
library() {
  TETHER_HUB_URL="$FLEET_ORIGIN" TETHER_HUB_API_TOKEN="$WRITER_TOKEN" \
    "$CLIENT" builds "$@" --json 2>"$folder/build.log" | jq -er '.id | select(type == "number" and . > 0 and . == floor and . <= 9007199254740991)'
}

if [[ -n $UPLOAD ]]; then
  args=(upload "$UPLOAD")
  [[ $UPLOAD != -* ]] || args[1]="./$UPLOAD"
  if [[ -n $APP_ID ]]; then args+=(--app-id "$APP_ID"); fi
  if [[ -n $LABEL ]]; then args+=(--label "$LABEL"); fi
  id=$(library "${args[@]}") || {
    why=$(remedy writer-token '' "$folder/build.log")
    fail "Upload failed. ${why:+$why }Check the library before repeating it."
  }
elif [[ $BUILD == latest ]]; then
  args=(latest --app-id "$APP_ID" --platform "$PLATFORM")
  if [[ -n $LABEL ]]; then args+=(--label "$LABEL"); fi
  id=$(library "${args[@]}") || {
    if grep -qE 'did not accept|not allowed|certificate|Cannot reach|did not answer|failed \(HTTP|disk space' "$folder/build.log" 2>/dev/null; then
      fail "Cannot list builds. $(remedy writer-token "$doctor" "$folder/build.log")"
    fi
    fail 'Cannot find a matching build. Check the app, platform and label.'
  }
else
  id=$BUILD
fi
positive "$id" || fail 'Expected an upload, latest or a positive build ID.'
printf 'build-id=%s\n' "$id" >> "$GITHUB_OUTPUT"

if [[ $FLOWS == -* ]]; then FLOWS="./$FLOWS"; fi
args=(flow run "$FLOWS" --build "$id" --parallel "$PARALLEL" --ci-provider github --ci-commit "$GITHUB_SHA"
      --summary "$GITHUB_STEP_SUMMARY" --junit "$xml" --json)
if [[ $policy != any ]]; then args+=(--capabilities "$policy"); fi
if [[ $queue != 0 ]]; then args+=(--queue-seconds "$queue"); fi
if [[ $RETRIES != 0 ]]; then args+=(--retries "$RETRIES"); fi
if [[ -n $DASHBOARD_ORIGIN ]]; then args+=(--dashboard-origin "$DASHBOARD_ORIGIN"); fi
if [[ -n $workflow_url ]]; then args+=(--ci-job-url "$workflow_url"); fi
status=0
TETHER_HUB_URL="$FLEET_ORIGIN" TETHER_HUB_API_TOKEN="$CONTROL_TOKEN" TETHER_HUB_RUN_TOKEN="$WRITER_TOKEN" \
  "$CLIENT" "${args[@]}" >"$report" 2>"$folder/run.log" || status=$?
printf 'exit-code=%s\n' "$status" >> "$GITHUB_OUTPUT"
if [[ -s $xml ]]; then printf 'junit=%s\n' "$xml" >> "$GITHUB_OUTPUT"; fi
case "$status" in
  0) outcome='The flows passed' ;;
  1) outcome='At least one flow failed' ;;
  130|143) outcome='The run was cancelled' ;;
  *) outcome='The run could not finish (an environment or setup problem)' ;;
esac
# The step's own exit status: the flows' unless require-report turns a pass into a failure.
step=$status
recorded=false
if jq -se --argjson code "$status" 'length == 1 and (.[0] | .exit_code == $code and (.flows | type == "array"))' "$report" >/dev/null 2>&1; then
  printf 'results=%s\n' "$report" >> "$GITHUB_OUTPUT"
  reporting=$(jq -r '.reporting | strings' "$report")
  if run_id=$(jq -er '.run_id | strings | select(length == 36 and test("^[a-fA-F0-9]{8}(-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}$"))' "$report"); then
    printf 'run-id=%s\n' "$run_id" >> "$GITHUB_OUTPUT"
    if [[ -n $DASHBOARD_ORIGIN ]]; then
      jq -r --arg origin "$DASHBOARD_ORIGIN" '
        ($origin | ascii_downcase | rtrimstr("/") | sub(":0*443$"; "") | sub(":0+(?<port>[1-9][0-9]*)$"; ":\(.port)")) as $base
        | ($base + "/?run=" + .run_id) as $run
        | select(.run_url == ($run + "#runs"))
        | "run-url=" + .run_url,
          (.first_failure_url | strings | select(startswith($run) and
            (ltrimstr($run) | test("\\A&case=[1-9][0-9]*(&step=[1-9][0-9]*)?#runs\\z"))) | "first-failure-url=" + .)
      ' "$report" >> "$GITHUB_OUTPUT"
    fi
  fi
  # A run counts as recorded only when the hub gave it an ID and the client did not report a
  # problem. A client older than the reporting field gives only the ID, also for a run whose
  # later reports the hub refused, so the ID alone is not enough when the record is required.
  case "$reporting" in
    recorded) [[ -n ${run_id-} ]] && recorded=true || why='The hub gave it no run ID.' ;;
    '')
      if [[ -n ${run_id-} && $require_report != true ]]; then recorded=true
      elif [[ -n ${run_id-} ]]; then why='This tether-fleet is too old to say whether the hub recorded the whole run: use install: true, or a newer tether-fleet.'
      elif [[ $status == 0 ]]; then why='The hub gave it no run ID.'
      else why='The run stopped before the hub could record it.'
      fi ;;
    incomplete) why="The hub's record of this run is incomplete: a report did not reach it." ;;
    token_refused) why="The hub did not accept the writer-token input: it is wrong, expired or revoked. Create a Build write token in the hub's Settings > Tokens and update the secret." ;;
    token_not_allowed) why="The writer-token input may not record runs. Use a Build write token from the hub's Settings > Tokens, not a Device control token." ;;
    skipped) why='The hub records up to 500 flows in one run.' ;;
    failed) why="The hub could not be reached, its certificate was not accepted, or it failed. $doctor" ;;
    *) why='The client did not say that the hub recorded it.' ;;
  esac
  if [[ $recorded == false ]]; then
    if [[ $require_report == true ]]; then
      # stdout carries workflow commands; the job log shows them as annotations.
      printf '::error title=Fleet run not recorded::The hub did not record this run. %s %s, but require-report is true, so this step fails.\n' "$why" "$outcome"
      if [[ $status == 0 ]]; then step=2; fi
    else
      printf '::warning title=Fleet run not recorded::The hub did not record this run. %s %s; the step result follows the flows.\n' "$why" "$outcome"
    fi
  fi
elif [[ $status == 0 ]]; then
  fail 'Missing or invalid flow report.'
fi
case "$status" in
  0) echo 'Fleet: the flows passed.' >&2 ;;
  2)
    why=$(remedy control-token '' "$folder/run.log" "$report")
    printf 'Fleet: %s. %sCheck the summary and private reports (exit code 2).\n' "$outcome" "${why:+$why }" >&2 ;;
  *) printf 'Fleet: %s (exit code %s). Check the summary and private reports.\n' "$outcome" "$status" >&2 ;;
esac
exit "$step"
