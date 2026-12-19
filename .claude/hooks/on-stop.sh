#!/bin/bash
# A Claude Code Stop hook (see .claude/settings.json): in a cloud session, Claude may only finish
# once Scripts/check.sh passes.
#
# Exit 0 lets Claude stop. Exit 2 sends it back to work with what was printed to standard error.
# After three failed tries in a row the hook lets Claude stop and says so, so that a check it
# cannot fix does not keep the session running; CI runs the same script on the pull request.
#
# On your own Mac the hook does nothing: the checks would queue behind every other build on the
# machine each time Claude finishes a turn. Run `Scripts/check.sh` or `make check` there yourself.
[ "${CLAUDE_CODE_REMOTE:-}" = "true" ] || exit 0
cd "${CLAUDE_PROJECT_DIR:-}" || exit 2

log="${TMPDIR:-/tmp}/tether-check.log"
tries="${TMPDIR:-/tmp}/tether-check.tries"

if bash Scripts/check.sh > "$log" 2>&1 < /dev/null; then
    rm -f "$tries"
    exit 0
fi

echo try >> "$tries"
if [ "$(wc -l < "$tries")" -gt 3 ]; then
    rm -f "$tries"
    printf '{"systemMessage": "%s %s"}\n' \
        "Scripts/check.sh is still failing after three tries; stopping anyway." \
        "Run it again before merging."
    exit 0
fi

{
    echo "Scripts/check.sh failed. The end of its output:"
    tail -n 60 "$log"
} >&2
echo "Checks failed"
exit 2
