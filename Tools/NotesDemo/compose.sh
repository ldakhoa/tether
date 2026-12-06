#!/bin/bash
# Makes the README's loop GIF (and an MP4 of the same picture, for posts) from what
# `SCENE=loop Tools/NotesDemo/record.sh` recorded: on the left an agent's transcript, drawn here
# as a plain dark text panel whose lines appear in step with the timeline; on the right Tether's
# window as filmed. The builds and waits play four times faster, marked "▶▶ ×4" on the picture
# while they do. What the transcript says is in loop-transcript.json, next to this script.
#
#   # 1. Record (from a terminal with Screen Recording and Accessibility permission):
#   SCENE=loop RECORD=/tmp/tether-loop/loop.mov WORK=/tmp/tether-loop Tools/NotesDemo/record.sh
#   # 2. Compose:
#   Tools/NotesDemo/compose.sh /tmp/tether-loop ~/Desktop/tether-loop.gif
#
#   # A preview without a film, from a rehearsal's still screenshots (WORK/loop-stills):
#   SCENE=loop WORK=/tmp/tether-loop Tools/NotesDemo/record.sh
#   STILLS=1 Tools/NotesDemo/compose.sh /tmp/tether-loop /tmp/tether-loop-preview.gif
#
# The first argument is record.sh's WORK folder: it holds loop-timeline.json, the film
# (loop.mov, or MOVIE=<file>), the approval panel's film (loop-approval-1.mov) and, for a
# preview, loop-stills/. Writes <out.gif> and <out>.mp4 beside it.
#
# Environment:
#   MOVIE=<file.mov>    the window's film (default: <work>/loop.mov, else the newest .mov there
#                       that is not an approval film)
#   STILLS=1            use <work>/loop-stills instead of a film (a preview: the approval panel
#                       is then only outlined, with its real wording)
#   TRANSCRIPT=<json>   the transcript's wording (default loop-transcript.json beside this script)
#   WIDTH=<px>          width of the GIF (default 1000)
#   FPS=<n>             frames per second (default 14)
#   SPEED=<n>           how much faster the builds and waits play (default 4)
#   OFFSET=<s>          seconds added to the timeline when reading the film, if the transcript
#                       runs ahead of (negative) or behind (positive) the picture
#   COLORS=<n>          colours in the GIF's palette (default 256; fewer makes it smaller)
#
# Requires ffmpeg (on PATH or in /opt/homebrew/bin). The frames are drawn in sRGB and neither
# output carries a colour profile, so nothing names the display the film was made on.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
work="${1:?usage: compose.sh <record.sh WORK folder> <out.gif>}"
out="${2:?usage: compose.sh <record.sh WORK folder> <out.gif>}"
case "$out" in *.gif) ;; *) echo "The output must end in .gif." >&2; exit 64 ;; esac
mp4="${out%.gif}.mp4"

ffmpeg="$(command -v ffmpeg || true)"
[ -n "$ffmpeg" ] || { [ -x /opt/homebrew/bin/ffmpeg ] && ffmpeg=/opt/homebrew/bin/ffmpeg; }
[ -n "$ffmpeg" ] || { echo "compose.sh needs ffmpeg (brew install ffmpeg)." >&2; exit 1; }

timeline="$work/loop-timeline.json"
[ -f "$timeline" ] || { echo "No $timeline: run SCENE=loop record.sh with WORK=$work first." >&2; exit 1; }
: "${TRANSCRIPT:=$here/loop-transcript.json}"
: "${WIDTH:=1000}"
: "${FPS:=14}"
: "${SPEED:=4}"
: "${OFFSET:=0}"
: "${COLORS:=256}"

tmp="$(mktemp -d "${TMPDIR:-/tmp}/tether-compose.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

picture=()
if [ "${STILLS:-0}" = 1 ]; then
    picture=(--stills "$work/loop-stills")
else
    movie="${MOVIE:-}"
    if [ -z "$movie" ]; then
        if [ -f "$work/loop.mov" ]; then
            movie="$work/loop.mov"
        else
            movie="$(ls -t "$work"/*.mov 2>/dev/null | grep -v '/loop-approval-' | head -1 || true)"
        fi
    fi
    [ -n "$movie" ] && [ -f "$movie" ] || { echo "No film in $work; set MOVIE, or STILLS=1 for a preview." >&2; exit 1; }
    picture=(--movie "$movie")
    [ -f "$work/loop-approval-1.mov" ] && picture+=(--approval "$work/loop-approval-1.mov")
fi

echo "==> Drawing the frames"
xcrun swiftc -O -o "$tmp/compose" "$here/compose.swift" 2>"$tmp/swiftc.log" \
    || { cat "$tmp/swiftc.log" >&2; exit 1; }
read -r width height frames seconds < <("$tmp/compose" --timeline "$timeline" --transcript "$TRANSCRIPT" \
    "${picture[@]}" --frames "$tmp/frames" --fps "$FPS" --width "$WIDTH" --speed "$SPEED" --offset "$OFFSET")
echo "    $frames frames, ${width}x${height}, $seconds s"

echo "==> Writing the GIF"
# One palette for the whole clip, from what changes between frames; only the changed rectangle
# of each frame is redrawn, which keeps a mostly still picture small.
"$ffmpeg" -v error -y -framerate "$FPS" -i "$tmp/frames/%05d.png" \
    -vf "palettegen=max_colors=$COLORS:stats_mode=diff" "$tmp/palette.png"
"$ffmpeg" -v error -y -framerate "$FPS" -i "$tmp/frames/%05d.png" -i "$tmp/palette.png" \
    -lavfi "paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle" -loop 0 "$out"

echo "==> Writing the MP4"
"$ffmpeg" -v error -y -framerate "$FPS" -i "$tmp/frames/%05d.png" \
    -c:v libx264 -pix_fmt yuv420p -crf 18 -preset slow -movflags +faststart \
    -color_primaries bt709 -color_trc bt709 -colorspace bt709 "$mp4"

size=$(stat -f %z "$out")
echo "$out: $((size / 1024)) KB"
echo "$mp4: $(( $(stat -f %z "$mp4") / 1024 )) KB"
if [ "$size" -gt $((8 * 1024 * 1024)) ]; then
    echo "The GIF is over 8 MB: lower WIDTH, FPS or COLORS." >&2
elif [ "$size" -gt $((5 * 1024 * 1024)) ]; then
    echo "The GIF is over 5 MB: consider COLORS=128 or FPS=12." >&2
fi
