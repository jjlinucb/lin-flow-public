#!/usr/bin/env bash
# Did Windows App notice each dictation? Run it on a Mac within a minute of dictating two or three
# different phrases in a row into Windows App. README, "Dictating into Windows App", says why
# this can go wrong.
#
#   bash next/scripts/check-windows-app.sh [minutes]   # looks back 5 minutes by default
#
# Reads only: Lin Flow's log for when it pasted, and macOS's log for when Windows App looked at
# the clipboard. Prints times, never what was said. macOS keeps those lines for only a
# few minutes. Exits 0 when every dictation was noticed, 1 when one was not, 2 when it cannot tell.
set -euo pipefail
minutes="${1:-5}"
[[ "$minutes" =~ ^[1-9][0-9]*$ ]] || { echo "usage: check-windows-app.sh [minutes]" >&2; exit 2; }
app="/Applications/Lin Flow.app/Contents/MacOS/lin-flow-next"
log="$HOME/Library/Logs/Lin Flow/lin-flow.log"

if ! grep -qa LinFlowKeyboardPanel "$app" 2>/dev/null; then
    echo "The installed Lin Flow is missing or older than the Windows App fix. Pull, quit it from its"
    echo "menu bar icon, then: bash next/scripts/mac-build.sh --install"
    exit 2
fi
echo "Installed Lin Flow has the Windows App fix."

since=$(date -v-"${minutes}"M "+%Y-%m-%d %H:%M:%S")
# "<date> <time> <wait in ms>" for each paste into Windows App.
pastes=$(awk -v since="$since" '($1 " " $2) >= since && /paste: com.microsoft.rdc.macos is a remote desktop/ { print $1, $2, $(NF-1) }' "$log")
if [[ -z "$pastes" ]]; then
    echo "No dictation into Windows App in the last $minutes minutes. Dictate three different phrases"
    echo "in a row there, without clicking in between, then run this again."
    exit 2
fi
# "<date> <time> looked" when Windows App reads the clipboard, "wrote" when any app writes it.
events=$(/usr/bin/log show --start "$since" --info --debug --style compact --predicate \
    '(process == "Windows App" AND subsystem == "com.apple.CFPasteboard" AND eventMessage CONTAINS "GetItemCount" AND eventMessage CONTAINS "general") OR (process == "pboard" AND eventMessage CONTAINS "begin-generation")' |
    awk '$1 ~ /^[0-9]+-/ { print $1, $2, (/begin-generation/ ? "wrote" : "looked") }')

# Noticed means Windows App looked at the clipboard after the text went on it and before the
# paste key: within the wait, plus the 0.12 s remote.rs spends on the keyboard. Lin Flow's own write is in the same log: without it, macOS has
# already dropped that moment and nothing can be said about it.
awk '
    function seconds(t,  p) { split(t, p, ":"); return p[1] * 3600 + p[2] * 60 + p[3] }
    FILENAME == ARGV[1] { if (NF) { day[++n] = $1; at[n] = seconds($2); what[n] = $3 }; next }
    {
        t = seconds($2); wrote = seen = 0
        for (i = 1; i <= n; i++) if (day[i] == $1 && at[i] >= t && at[i] < t + 0.12 + $3 / 1000) {
            if (what[i] == "wrote") wrote = 1
            else if (wrote) seen = 1
        }
        if (seen) say = "noticed"
        else if (wrote) { say = "NOT noticed: it may have pasted the text before it"; missed = 1 }
        else { say = "cannot tell: gone from the log of macOS. Dictate again and run this right after"; gone = 1 }
        printf "%s  %s\n", substr($2, 1, 8), say
    }
    END { exit missed ? 1 : gone ? 2 : 0 }
' <(echo "$events") <(echo "$pastes")
