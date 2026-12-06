# The loop scene (SCENE=loop) of record.sh, which sources this file inside its simulator session:
# an agent, here the `tether` command, closes the loop on a change to Notes Demo. It edits the
# code, builds and runs it with Tether's Build & Run (`build_and_run`, which Tether asks the person
# about first), reads the screen as text, sees the bug, fixes it, builds again and confirms.
# Nothing is faked: the builds are real xcodebuild runs of a copy of Notes Demo, the approval is
# Tether's own panel answered with its own controls, and every output shown comes from the run.
#
# The story, with the code it changes in the copy (never in the tracked NotesDemo.swift):
#   1. The request: title the list with the number of notes matching the search.
#   2. The first edit titles the list "\(matches.count) Notes", counting the notes whose title
#      contains the search text. The bug: with an empty search, `localizedStandardContains("")`
#      is false for every title, so the large title reads "0 Notes" above a full list.
#   3. `tether build-run`: Tether asks first; the prompt is answered (see APPROVE below), the
#      app builds, installs and opens on the mirror; `tether wait-for` waits for its first note.
#   4. `tether elements`: the screen as text shows the "0 Notes" heading.
#   5. The fix: an empty search matches every note.
#   6. `tether build-run` again, `tether wait-for "<n> Notes"`, and a final screenshot.
#
# Before filming, the copy gets two changes the story does not show: it starts signed in (Build
# & Run launches it without arguments), and the bottom bar says "Updated just now" instead of
# the count, so the only count on screen is the title the story is about.
#
# Before filming, the copy is built once with xcodebuild into the very folder Tether's Build &
# Run uses for it, so the filmed builds are incremental. It writes $WORK/loop-timeline.json: one
# entry per step with its start and end in seconds since the recording started (since the scene
# started when nothing is filmed), the command shown and an excerpt of its real output.
# Tools/NotesDemo/compose.sh turns that and the film into the README's GIF.
#
# Settings (environment):
#   APPROVE=always|once   how the approval is answered (default always): `always` chooses
#                         Allow ▸ Always for tether-cli, so the second build is not asked about
#                         again (the choice is saved in the Debug app's preferences, which the
#                         scene puts back afterwards, which is why it will not start while another
#                         copy of the Debug app runs); `once` presses Allow Once for each build.
#                         Either way it is answered with Accessibility actions on the panel's own
#                         controls, not with mouse or keyboard events: the terminal running the
#                         scene needs Accessibility permission.
#   APPROVE_HOLD=<s>      how long the prompt stays on screen before it is answered (default 2.5)
#   LOOP_DIR=<folder>     where the copy and its project are written (default /tmp/NotesDemo; the
#                         approval prompt and the Agent tab show its path, so it is short and
#                         names no one). It is replaced on each run, and only when the scene made it.
#   STILLS=0|1            take a screenshot of the device after each step into $WORK/loop-stills,
#                         for compose.sh's preview mode (default 1 when not filming, 0 when
#                         filming, since each screenshot is a tool call the film would show)
#
# record.sh's session provides: $udid, $WORK, $here, $repo, $tether_pid, $debug_bundle_id,
# $app_bundle_id, `t` (the `tether` command, aimed at this run's socket and device) and
# `debug_pids`.

loop_helper="$WORK/loop-helper"
: "${LOOP_DIR:=/tmp/NotesDemo}"
loop_dir="$LOOP_DIR"
loop_project="$loop_dir/NotesDemo.xcodeproj"
loop_source="$loop_dir/NotesDemo/NotesDemo.swift"
loop_derived=""
loop_history="$HOME/Library/Application Support/$debug_bundle_id/BuildHistory/builds.jsonl"
loop_history_backup="$WORK/loop-build-history.jsonl"
loop_timeline_lines="$WORK/loop-timeline.jsonl"
loop_timeline="$WORK/loop-timeline.json"
loop_stills="$WORK/loop-stills"
loop_origin=""
: "${APPROVE:=always}"
: "${APPROVE_HOLD:=2.5}"

case "$APPROVE" in
    always|once) ;;
    *) echo "APPROVE is always or once." >&2; exit 64 ;;
esac

# Replaces one exact piece of the copy's source with another, and prints the change as a diff
# (the lines that changed, without the indentation they share). Fails when the piece is not there exactly
# once, so a change to NotesDemo.swift that breaks the story stops the scene instead of filming a
# wrong one.
loop_edit() {
    /usr/bin/python3 -I - "$loop_source" "$1" "$2" <<'PY'
import sys
path, old, new = sys.argv[1], sys.argv[2], sys.argv[3]
text = open(path, encoding="utf-8").read()
if text.count(old) != 1:
    sys.exit(f"loop scene: expected the text once in NotesDemo.swift, found it {text.count(old)} times:\n  {old}")
open(path, "w", encoding="utf-8").write(text.replace(old, new))
lines = [("-", l) for l in old.splitlines()] + [("+", l) for l in new.splitlines()]
indent = min((len(l) - len(l.lstrip()) for _, l in lines if l.strip()), default=0)
for sign, line in lines:
    print(sign + " " + line[indent:].rstrip())
PY
}

# The edits, as exact text, each found once in the tracked source.
loop_count_old='Text("\(SampleNotes.all.count) Notes")'
loop_count_new='Text("Updated just now")'
loop_title_old='.navigationTitle("Notes")'
loop_title_new='.navigationTitle("\(matches.count) Notes")'
loop_matches_anchor='    @State private var columns = NavigationSplitViewVisibility.all'
loop_matches_buggy='    private var matches: [Note] {
        SampleNotes.all.filter { $0.title.localizedStandardContains(search) }
    }'
loop_filter_buggy='SampleNotes.all.filter { $0.title.localizedStandardContains(search) }'
loop_filter_fixed='SampleNotes.all.filter { search.isEmpty || $0.title.localizedStandardContains(search) }'

loop_now() { "$loop_helper" now; }

# Records a step: loop_note <id> <start> <end> <command>, with the output on stdin.
loop_note() {
    "$loop_helper" note "$loop_timeline_lines" "$loop_origin" "$1" "$2" "$3" "$4"
}

loop_still() {
    [ "$STILLS" = 1 ] || return 0
    mkdir -p "$loop_stills"
    t screenshot -o "$loop_stills/$1.png" >/dev/null 2>&1 || echo "  (no still for $1)"
}

# MARK: - Before Tether starts

loop_prepare() {
    if [ "$APPROVE" = always ] && [ -n "$(debug_pids)" ]; then
        echo "Another copy of Tether Debug is running. APPROVE=always saves a choice in the Debug app's" >&2
        echo "preferences, which the scene can only put back when no other copy shares them: quit it," >&2
        echo "or use APPROVE=once." >&2
        exit 1
    fi
    say "Writing the Xcode project for Notes Demo"
    if [ -e "$loop_dir" ] && [ ! -f "$loop_dir/.tether-loop-scene" ]; then
        echo "$loop_dir exists and was not made by this scene; set LOOP_DIR to another folder." >&2
        exit 1
    fi
    rm -rf "$loop_dir" "$loop_stills" "$loop_timeline_lines" "$loop_timeline"
    "$here/loop-project.sh" "$loop_dir" >/dev/null
    touch "$loop_dir/.tether-loop-scene"
    # Build & Run launches the app without arguments; the copy starts on the notes.
    loop_edit '@State private var isSignedIn = UserDefaults.standard.bool(forKey: "SignedIn")' \
        '@State private var isSignedIn = true' >/dev/null
    loop_edit "$loop_count_old" "$loop_count_new" >/dev/null
    loop_expected="$(grep -c 'Note(id: ' "$loop_source")"

    # Tether's Build & Run builds each project in a folder of its own under the Debug app's
    # Caches/Builds; build there now so the filmed builds only compile what the edits change.
    loop_derived="$HOME/Library/Caches/$debug_bundle_id/Builds/$("$loop_helper" derived-folder "$loop_project")"
    if [ -f "$loop_history" ]; then cp "$loop_history" "$loop_history_backup"; else rm -f "$loop_history_backup"; fi
    say "Building Notes Demo once before filming"
    local started; started="$(loop_now)"
    "$repo/Scripts/heavy.sh" xcodebuild -project "$loop_project" -scheme NotesDemo -configuration Debug \
        -destination "platform=iOS Simulator,id=$udid" -derivedDataPath "$loop_derived" build -quiet \
        >"$WORK/loop-warm.log" 2>&1 || { echo "The warm-up build failed; see $WORK/loop-warm.log" >&2; exit 1; }
    echo "Warm-up build: $(awk -v a="$started" -v b="$(loop_now)" 'BEGIN { printf "%.1f", b - a }') s"
}

# MARK: - The scene

# Runs one `tether` command as the agent's step: shows it, keeps its output in $loop_out and its
# exit status in $loop_status, and records the step.
loop_step() {
    local id="$1"; shift
    printf '\033[36m$ tether %s\033[0m\n' "$*"
    local started; started="$(loop_now)"
    loop_status=0
    loop_out="$(t "$@" 2>&1)" || loop_status=$?
    local ended; ended="$(loop_now)"
    printf '%s\n' "$loop_out" | sed 's/^/  /'
    printf '%s\n' "$loop_out" | loop_note "$id" "$started" "$ended" "tether $*"
    awk -v a="$started" -v b="$ended" -v id="$id" 'BEGIN { printf "  [%s: %.1f s]\n", id, b - a }'
}

# Starts the helper that answers the next approval prompt; loop_approval_done waits for it.
loop_approval_start() {
    local mode="$1" index="$2" within="$3"
    local args=("$tether_pid" "$APPROVE_HOLD" "$mode")
    [ -n "$within" ] && args+=(--within "$within")
    [ -n "${RECORD:-}" ] && args+=("$WORK/record-window" 1.5 "$WORK/loop-approval-$index.mov")
    "$loop_helper" approve "${args[@]}" >"$WORK/loop-approval-$index.txt" 2>&1 &
    loop_approver=$!
}

loop_approval_done() {
    local index="$1" status=0 file="$WORK/loop-approval-$index.txt"
    wait "$loop_approver" || status=$?
    grep -qx 'not-asked' "$file" && return 0
    local shown answered title detail how="$APPROVE"
    shown="$(sed -n 's/^shown //p' "$file")"
    answered="$(sed -n 's/^answered //p' "$file")"
    title="$(sed -n 's/^title //p' "$file")"
    detail="$(sed -n 's/^detail //p' "$file")"
    if [ "$status" != 0 ] || [ -z "$answered" ]; then
        echo "The approval was not answered:" >&2
        cat "$file" >&2
        return 1
    fi
    if grep -qx 'answered-elsewhere' "$file"; then
        how="by someone at the Mac"
        echo "  Someone at the Mac answered the prompt before the scene did; record again for the film." >&2
    fi
    printf '%s\n%s\n' "$title" "$detail" | loop_note "approval-$index" "$shown" "$answered" "$how"
    echo "  [approval: on screen $(awk -v a="$shown" -v b="$answered" 'BEGIN { printf "%.1f", b - a }') s, answered $how]"
}

# Builds and runs the copy as the agent does, answering the prompt when it comes. After an
# "Always" the next build is not asked about; if it is all the same (the first prompt was answered
# Allow Once by someone at the Mac), it is answered Allow Once.
loop_build_run() {
    local id="$1" index="$2"
    if [ "$index" = 1 ] || [ "$APPROVE" = once ]; then
        loop_approval_start "$APPROVE" "$index" ""
    else
        loop_approval_start once "$index" 4
    fi
    loop_step "$id" build-run "$loop_project" --scheme NotesDemo
    loop_approval_done "$index" || exit 1
    [ "$loop_status" = 0 ] || { echo "build-run failed." >&2; exit 1; }
}

loop_run() {
    # The times count from the start of the film: record-window creates the movie file as it starts.
    # If the file is not there yet, record.sh started the film 1.5 s ago and filming starts about
    # half a second after that; compose.sh's OFFSET corrects what remains.
    loop_origin=""
    local entered; entered="$(loop_now)"
    if [ -n "${RECORD:-}" ]; then
        for _ in $(seq 1 20); do [ -f "$RECORD" ] && break; sleep 0.1; done
        loop_origin="$("$loop_helper" created "$RECORD" 2>/dev/null || true)"
        if [ -z "$loop_origin" ]; then
            echo "The film has no file yet; the timeline counts from about when it started." >&2
            loop_origin="$(awk -v t="$entered" 'BEGIN { printf "%.3f", t - 1 }')"
        fi
    fi
    [ -n "$loop_origin" ] || loop_origin="$entered"
    : "${STILLS:=$([ -n "${RECORD:-}" ] && echo 0 || echo 1)}"
    say "Closing the loop on Notes Demo as an agent"
    loop_still start
    printf 'Title the notes list with how many notes match the search.\n' |
        loop_note request "$(loop_now)" "$(loop_now)" ""
    sleep 1.5

    local started; started="$(loop_now)"
    # The anchor line is printed as removed and added again; the diff keeps only what is new.
    loop_edit "$loop_matches_anchor" "$loop_matches_anchor"$'\n'"$loop_matches_buggy" | tail -n +3 >"$WORK/loop-edit.diff"
    loop_edit "$loop_title_old" "$loop_title_new" >>"$WORK/loop-edit.diff"
    loop_note edit "$started" "$(loop_now)" "Edit NotesDemo.swift" <"$WORK/loop-edit.diff"
    sed 's/^/  /' "$WORK/loop-edit.diff"
    sleep 1

    loop_build_run build 1
    loop_step launched wait-for Groceries --within 20
    loop_still launched
    sleep 1

    loop_step elements elements
    sleep 1.5

    started="$(loop_now)"
    loop_edit "$loop_filter_buggy" "$loop_filter_fixed" >"$WORK/loop-fix.diff"
    loop_note fix "$started" "$(loop_now)" "Edit NotesDemo.swift" <"$WORK/loop-fix.diff"
    sed 's/^/  /' "$WORK/loop-fix.diff"
    sleep 1

    loop_build_run rebuild 2
    loop_step wait-for wait-for "$loop_expected Notes" --within 15
    [ "$loop_status" = 0 ] || { echo "The count did not read \"$loop_expected Notes\"." >&2; exit 1; }
    loop_still wait-for
    sleep 1
    loop_step screenshot screenshot -o "$WORK/loop-final.png"
    sleep 2.5
    : | loop_note end "$(loop_now)" "$(loop_now)" ""
    "$loop_helper" timeline "$loop_timeline_lines" "$loop_timeline"
    echo "Timeline: $loop_timeline"
}

# MARK: - After Tether quits

loop_finish() {
    # The copy, the build folder Tether's Build & Run used for it, and the build history it
    # noted (put back only when no other copy of the Debug app could be writing it).
    [ -f "$loop_dir/.tether-loop-scene" ] && rm -rf "$loop_dir"
    # This run's socket, once its Tether has quit.
    if [ -n "${tether_pid:-}" ] && ! kill -0 "$tether_pid" 2>/dev/null; then rm -f "$socket" "$socket.state"; fi
    case "$loop_derived" in
        "$HOME/Library/Caches/$debug_bundle_id/Builds/NotesDemo-"*) rm -rf "$loop_derived" ;;
    esac
    if [ -n "$loop_derived" ] && [ -z "$(debug_pids)" ]; then
        if [ -f "$loop_history_backup" ]; then
            cp "$loop_history_backup" "$loop_history"
        else
            rm -f "$loop_history"
        fi
    fi
}
