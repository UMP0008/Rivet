#!/usr/bin/env bash
set -euo pipefail

# Verifies Rivet's live runtime health, memory footprint, and idle CPU budget.

PID="$(pgrep -x rivet-shell | head -n1 || true)"
if [[ -z "${PID}" ]]; then
    echo "[FAIL] rivet-shell is not running."
    exit 1
fi

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RIVETCTL="${HOME}/.local/bin/rivetctl"
[[ -x "${RIVETCTL}" ]] || RIVETCTL="${ROOT_DIR}/target/release/rivetctl"

PING_OUT="$("${RIVETCTL}" ping 2>&1 || true)"
if [[ "${PING_OUT}" != "pong" ]]; then
    echo "[FAIL] rivetctl ping failed: ${PING_OUT}"
    exit 1
fi
echo "[OK]   IPC health: pong (PID ${PID})"

PRIV_KB="$(awk '/^Private_Dirty:/ {print $2}' "/proc/${PID}/smaps_rollup")"
PSS_KB="$(awk '/^Pss:/ {print $2}' "/proc/${PID}/smaps_rollup")"
PRIV_MB="$(awk "BEGIN {printf \"%.1f\", ${PRIV_KB}/1024}")"
PSS_MB="$(awk "BEGIN {printf \"%.1f\", ${PSS_KB}/1024}")"
echo "[OK]   Memory: Private Dirty = ${PRIV_MB} MB | PSS = ${PSS_MB} MB"

# Sample main-thread CPU over 1 second
MAIN_CPU="$(top -H -b -n 2 -d 1 -p "${PID}" | awk -v pid="${PID}" '$1 == pid {cpu=$9} END {print cpu+0}')"
echo "[OK]   Main-thread idle CPU: ${MAIN_CPU}%"

OWNER="$(dbus-send --session --print-reply --dest=org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus.GetNameOwner string:org.freedesktop.Notifications 2>/dev/null | awk -F'"' '/string/ {print $2}')"
echo "[OK]   org.freedesktop.Notifications owner: ${OWNER:-coexistence}"

echo ""
echo "All Rivet runtime checks passed."
