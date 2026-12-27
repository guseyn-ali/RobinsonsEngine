#!/usr/bin/env bash
# Run every `mtr ... scan` over the whole game install and save the reports.
#
#   export MTR_GAME="$HOME/Downloads/Meet the Robinson"
#   scripts/scan-all.sh                 # reports go to target/scan/
#   scripts/scan-all.sh target/scan-new # somewhere else, e.g. to compare:
#   diff -r target/scan target/scan-new
#
# Reports contain names from the game files, so they stay under target/ (git-ignored).
# Exit status is non-zero if any scan fails to run.
set -euo pipefail

cd "$(dirname "$0")/.."
game="${MTR_GAME:-}"
if [[ -z "$game" || ! -d "$game/data_dx" ]]; then
    echo "Set MTR_GAME to the game install (the folder containing data/ and data_dx/)." >&2
    exit 2
fi
out="${1:-target/scan}"
mkdir -p "$out"

cargo build -q --release -p mtr-tool
mtr=target/release/mtr

status=0
for group in dbl tex mesh mat skel anim world light props sound campath sx vm cut particle tables lang font varlib navmesh driven vis; do
    report="$out/$group.txt"
    if "$mtr" "$group" scan "$game" >"$report" 2>&1; then
        result="ok"
    else
        result="FAILED (exit $?)"
        status=1
    fi
    printf '%-6s %-8s %s\n' "$group" "$result" "$(head -n 1 "$report")"
    # Surface anything that looks like a problem.
    grep -iE 'problem|fail|error' "$report" | grep -viE '\b0 [a-z0-9 ]*(problems|failed|errors)\b' | head -n 5 | sed 's/^/         /' || true
done

if "$mtr" sound emitters "$game" >"$out/emitters.txt" 2>&1; then
    result="ok"
else
    result="FAILED (exit $?)"
    status=1
fi
printf '%-6s %-8s %s\n' "emit" "$result" "$(head -n 1 "$out/emitters.txt")"

echo "reports: $out/"
exit $status
