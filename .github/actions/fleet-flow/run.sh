#!/usr/bin/env bash
set -euo pipefail
umask 077
export -n CONTROL_TOKEN WRITER_TOKEN FLEET_ORIGIN
unset TETHER_HUB_API_TOKEN TETHER_HUB_RUN_TOKEN TETHER_HUB_URL

fail() { printf 'Fleet: %s\n' "$1" >&2; exit 2; }
positive() { [[ $1 =~ ^[1-9][0-9]{0,17}$ ]]; }

[[ -n $CONTROL_TOKEN && -n $WRITER_TOKEN && $CONTROL_TOKEN != "$WRITER_TOKEN" && -n $FLEET_ORIGIN ]] || fail 'Supply a hub and separate control and writer tokens.'
[[ $PARALLEL =~ ^([1-9]|1[0-6])$ ]] || fail 'parallel must be 1 through 16.'
[[ $RETRIES =~ ^[0-3]$ ]] || fail 'retries must be 0 through 3.'
[[ -z $APP_ID ]] || positive "$APP_ID" || fail 'Invalid app-id.'
[[ -n $FLOWS && -e $FLOWS && ! -L $FLOWS ]] || fail 'Choose a flow file or directory.'
[[ -z $DASHBOARD_ORIGIN || $DASHBOARD_ORIGIN == https://* ]] || fail 'dashboard-origin requires HTTPS.'

folder=$(mktemp -d "$RUNNER_TEMP/fleet-results.XXXXXXXX")
report="$folder/results.json"
xml="$folder/results.xml"
library() {
  TETHER_HUB_URL="$FLEET_ORIGIN" TETHER_HUB_API_TOKEN="$WRITER_TOKEN" \
    "$CLIENT" builds "$@" --json 2>"$folder/build.log" | jq -er '.id | select(type == "number" and . > 0 and . == floor and . <= 9007199254740991)'
}

if [[ -n $UPLOAD ]]; then
  [[ -z $BUILD && -z $PLATFORM ]] || fail 'Do not combine upload with build or platform.'
  [[ -f $UPLOAD && ! -L $UPLOAD ]] || fail 'Choose a regular build archive.'
  args=(upload "$UPLOAD")
  [[ $UPLOAD != -* ]] || args[1]="./$UPLOAD"
  if [[ -n $APP_ID ]]; then args+=(--app-id "$APP_ID"); fi
  if [[ -n $LABEL ]]; then args+=(--label "$LABEL"); fi
  id=$(library "${args[@]}") || fail 'Upload failed. Check the library before repeating it.'
elif [[ $BUILD == latest ]]; then
  [[ -n $APP_ID && ($PLATFORM == ios || $PLATFORM == android) ]] || fail 'latest needs app-id and platform (ios or android).'
  args=(latest --app-id "$APP_ID" --platform "$PLATFORM")
  if [[ -n $LABEL ]]; then args+=(--label "$LABEL"); fi
  id=$(library "${args[@]}") || fail 'Cannot find a matching build. Check the app, platform, label and hub access.'
else
  [[ -z $APP_ID && -z $LABEL && -z $PLATFORM ]] || fail 'A build ID cannot be combined with selection filters.'
  id=$BUILD
fi
positive "$id" || fail 'Expected an upload, latest or a positive build ID.'
printf 'build-id=%s\n' "$id" >> "$GITHUB_OUTPUT"

if [[ $FLOWS == -* ]]; then FLOWS="./$FLOWS"; fi
args=(flow run "$FLOWS" --build "$id" --parallel "$PARALLEL" --ci-provider github --ci-commit "$GITHUB_SHA"
      --summary "$GITHUB_STEP_SUMMARY" --junit "$xml" --json)
if [[ $RETRIES != 0 ]]; then args+=(--retries "$RETRIES"); fi
if [[ -n $DASHBOARD_ORIGIN ]]; then args+=(--dashboard-origin "$DASHBOARD_ORIGIN"); fi
status=0
TETHER_HUB_URL="$FLEET_ORIGIN" TETHER_HUB_API_TOKEN="$CONTROL_TOKEN" TETHER_HUB_RUN_TOKEN="$WRITER_TOKEN" \
  "$CLIENT" "${args[@]}" >"$report" 2>"$folder/run.log" || status=$?
printf 'exit-code=%s\n' "$status" >> "$GITHUB_OUTPUT"
if [[ -s $xml ]]; then printf 'junit=%s\n' "$xml" >> "$GITHUB_OUTPUT"; fi
if jq -e --argjson code "$status" '.exit_code == $code and (.flows | type == "array")' "$report" >/dev/null 2>&1; then
  printf 'results=%s\n' "$report" >> "$GITHUB_OUTPUT"
  if run_id=$(jq -er '.run_id | strings | select(test("^[a-fA-F0-9]{8}(-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}$"))' "$report"); then
    printf 'run-id=%s\n' "$run_id" >> "$GITHUB_OUTPUT"
  else
    echo 'Fleet: no hub run was created. Check the writer token and reporting permissions.' >&2
  fi
elif [[ $status == 0 ]]; then
  fail 'Missing or invalid flow report.'
fi
if [[ $status != 0 ]]; then printf 'Fleet flow run exited with code %s. Check the summary and private reports.\n' "$status" >&2; fi
exit "$status"
