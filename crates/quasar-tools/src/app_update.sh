#!/bin/sh
# Runs as the desktop user after QUASAR exits. Only DNF is elevated.
set -u
PATH=/usr/bin:/bin
export PATH
umask 077
trap '' HUP
unset QUASAR_UPDATE_FAILED QUASAR_UPDATE_RECOVERY QUASAR_UPDATE_CANCELLED QUASAR_UPDATE_ERROR
old=$1
new=$2
candidate_sha256=${3:-}
recovery_sha256=${4:-}
parent_pid=${5:-}
action=${6:-upgrade}
protocol_log=${7:-}
if [ "$action" != "downgrade" ]; then
    action="upgrade"
fi
exe=/usr/bin/quasar-terminal
stage=$PWD
keep=0
err_detail=""

plog() {
    [ -n "$protocol_log" ] || return 0
    ts=$(LC_ALL=C /usr/bin/date '+%Y-%m-%d %H:%M:%S %z' 2>/dev/null || echo 'no-date')
    printf '[%s] [SH] %s\n' "$ts" "$*" >>"$protocol_log" 2>/dev/null || true
}

plog_block() {
    [ -n "$protocol_log" ] || return 0
    label=$1
    body=$2
    plog "--- BEGIN $label ---"
    if [ -n "$body" ]; then
        printf '%s\n' "$body" | /usr/bin/head -c 24576 >>"$protocol_log" 2>/dev/null || true
        printf '\n' >>"$protocol_log" 2>/dev/null || true
    else
        plog "(empty)"
    fi
    plog "--- END $label ---"
}

plog_file() {
    [ -n "$protocol_log" ] || return 0
    label=$1
    file=$2
    plog "--- BEGIN $label ($file) ---"
    if [ -f "$file" ]; then
        /usr/bin/head -c 24576 -- "$file" >>"$protocol_log" 2>/dev/null || true
        printf '\n' >>"$protocol_log" 2>/dev/null || true
    else
        plog "(missing)"
    fi
    plog "--- END $label ---"
}

plog_cmd() {
    [ -n "$protocol_log" ] || return 0
    label=$1
    shift
    out=$(LC_ALL=C LANG=C LANGUAGE= "$@" 2>&1 | /usr/bin/head -c 4096)
    rc=$?
    plog "$label (rc=$rc): $out"
}

cleanup() {
    if [ "$keep" -eq 0 ]; then
        /usr/bin/rm -f -- "$stage/candidate.rpm" "$stage/recovery.rpm" \
            "$stage/quasar-recovery" "$stage/update.sh" "$stage/dnf.log"
        /usr/bin/rmdir -- "$stage" 2>/dev/null || true
    fi
}
trap cleanup EXIT

start_app() {
    (cd "${HOME:-/}" || cd /; exec "$@") 9>&- &
}

set_error() {
    if [ -z "$err_detail" ]; then
        err_detail=$1
    fi
}

relaunch_after_failure() {
    plog "relaunch_after_failure: keep=$keep err_detail=$err_detail"
    plog "=== END OF UPDATE PROTOCOL (STATUS=FAILED) ==="
    if [ "$keep" -eq 1 ] && [ -x "$stage/quasar-recovery" ]; then
        start_app /usr/bin/env QUASAR_UPDATE_FAILED=1 QUASAR_UPDATE_RECOVERY="$stage" QUASAR_UPDATE_ERROR="$err_detail" "$stage/quasar-recovery"
    else
        start_app /usr/bin/env QUASAR_UPDATE_FAILED=1 QUASAR_UPDATE_ERROR="$err_detail" "$exe"
    fi
}

relaunch_after_cancel() {
    plog "relaunch_after_cancel: launching $exe with QUASAR_UPDATE_CANCELLED=1"
    plog "=== END OF UPDATE PROTOCOL (STATUS=CANCELLED) ==="
    start_app /usr/bin/env QUASAR_UPDATE_CANCELLED=1 "$exe"
}

installed() {
    LC_ALL=C LANG=C LANGUAGE= /usr/bin/rpm -q --queryformat '%{NAME} %{EPOCHNUM} %{VERSION}-%{RELEASE} %{ARCH}\n' quasar-terminal 2>/dev/null
}

valid() {
    [ "$(installed)" = "quasar-terminal 0 $1 x86_64" ] &&
        [ -x "$exe" ] && LC_ALL=C LANG=C LANGUAGE= /usr/bin/rpm -V --nomtime --nocontexts --nocaps quasar-terminal >/dev/null 2>&1
}

log_valid_state() {
    expected=$1
    cur=$(installed)
    exe_ok=0
    if [ -x "$exe" ]; then
        exe_ok=1
    fi
    verify_out=$(LC_ALL=C LANG=C LANGUAGE= /usr/bin/rpm -V --nomtime --nocontexts --nocaps quasar-terminal 2>&1 | /usr/bin/head -c 4096)
    verify_rc=$?
    plog "valid_check(expected='$expected'): installed='${cur:-none}' exe_executable=$exe_ok rpm_V_rc=$verify_rc"
    if [ -n "$verify_out" ]; then
        plog_block "rpm -V output" "$verify_out"
    fi
}

wait_parent() {
    case "$parent_pid" in
        ''|*[!0-9]*)
            plog "wait_parent: skipped (parent_pid='${parent_pid}')"
            return 0
            ;;
    esac
    plog "wait_parent: waiting for PID $parent_pid (up to 30s)"
    i=0
    while [ "$i" -lt 150 ] && kill -0 "$parent_pid" 2>/dev/null; do
        /usr/bin/sleep 0.2
        i=$((i + 1))
    done
    if kill -0 "$parent_pid" 2>/dev/null; then
        plog "wait_parent: WARNING parent PID $parent_pid still alive after $i iterations (~30s)"
    else
        plog "wait_parent: parent PID $parent_pid exited after $i iterations"
    fi
}

verify_sha256() {
    [ -n "$2" ] || {
        plog "verify_sha256($1): empty expected digest"
        return 1
    }
    actual=$(LC_ALL=C LANG=C LANGUAGE= /usr/bin/sha256sum -- "$1" 2>/dev/null | /usr/bin/awk '{print $1}')
    if [ "$actual" = "$2" ]; then
        plog "verify_sha256($1): OK ($actual)"
        return 0
    fi
    plog "verify_sha256($1): MISMATCH expected='$2' actual='${actual:-missing}'"
    return 1
}

dnf() {
    plog "exec dnf: /usr/bin/pkexec /usr/bin/env LC_ALL=C LANG=C LANGUAGE= /usr/bin/dnf5 --disable-repo='*' --setopt=localpkg_gpgcheck=0 --assumeyes $*"
    LC_ALL=C LANG=C LANGUAGE= /usr/bin/pkexec /usr/bin/env LC_ALL=C LANG=C LANGUAGE= /usr/bin/dnf5 --disable-repo='*' --setopt=localpkg_gpgcheck=0 --assumeyes "$@" 9>&- >"$stage/dnf.log" 2>&1
    rc=$?
    plog "dnf finished with rc=$rc"
    plog_file "dnf.log ($*)" "$stage/dnf.log"
    return "$rc"
}

read_dnf_log() {
    if [ -f "$stage/dnf.log" ]; then
        /usr/bin/tail -n 15 -- "$stage/dnf.log" 2>/dev/null | /usr/bin/tr '\r' ' ' | /usr/bin/tail -c 1600
    fi
}

dbus_state="unset"
if [ -n "${DBUS_SESSION_BUS_ADDRESS:-}" ]; then
    dbus_state="set"
fi
plog "update.sh started: pid=$$ ppid=${PPID:-unknown} old='$old' new='$new' action='$action' parent_pid='$parent_pid' stage='$stage' protocol_log='$protocol_log'"
plog "digests: candidate_sha256='$candidate_sha256' recovery_sha256='${recovery_sha256:-none}'"
plog "env: XDG_RUNTIME_DIR='${XDG_RUNTIME_DIR:-}' XDG_SESSION_TYPE='${XDG_SESSION_TYPE:-}' XDG_SESSION_ID='${XDG_SESSION_ID:-}' XDG_CURRENT_DESKTOP='${XDG_CURRENT_DESKTOP:-}' XDG_SESSION_DESKTOP='${XDG_SESSION_DESKTOP:-}' WAYLAND_DISPLAY='${WAYLAND_DISPLAY:-}' DISPLAY='${DISPLAY:-}' DBUS_SESSION_BUS_ADDRESS=$dbus_state LANG='${LANG:-}' LC_ALL='${LC_ALL:-}' LANGUAGE='${LANGUAGE:-}' HOME='${HOME:-}'"
plog_cmd "id" /usr/bin/id
plog_cmd "uname" /usr/bin/uname -a
if [ -f /etc/os-release ]; then
    os_summary=$(/usr/bin/grep -E '^(PRETTY_NAME|ID|VERSION_ID|VARIANT_ID)=' /etc/os-release 2>/dev/null | /usr/bin/tr '\n' '; ')
    plog "os-release: $os_summary"
fi
plog_cmd "rpm --version" /usr/bin/rpm --version
plog_cmd "rpm _pkgverify_level" /usr/bin/rpm --eval '%_pkgverify_level'
plog_cmd "dnf5 --version" /usr/bin/dnf5 --version
plog_cmd "pkexec --version" /usr/bin/pkexec --version
if [ -x /usr/bin/findmnt ]; then
    plog_cmd "findmnt stage" /usr/bin/findmnt -T "$stage" -o TARGET,FSTYPE,OPTIONS
fi
plog_cmd "df -h stage /usr" /usr/bin/df -h "$stage" /usr
plog_cmd "ls -la stage" /usr/bin/ls -la "$stage"
plog_cmd "ls -la exe" /usr/bin/ls -la "$exe"
plog_cmd "rpm -qa quasar/codebase" /usr/bin/rpm -qa 'quasar*' 'codebase*'
polkit_procs=$(LC_ALL=C /usr/bin/ps -eo pid,uid,comm 2>/dev/null | /usr/bin/grep -iE 'polkit|gnome-shell|lxqt-policy|mate-polkit|xfce-polkit|kded|plasma' | /usr/bin/head -n 20)
plog_block "polkit/desktop agents" "$polkit_procs"
if [ -n "${XDG_SESSION_ID:-}" ] && [ -x /usr/bin/loginctl ]; then
    plog_cmd "loginctl session" /usr/bin/loginctl show-session "$XDG_SESSION_ID" -p Type -p Class -p Active -p State -p Remote
fi

if [ ! -x /usr/bin/rpm ] || [ ! -x /usr/bin/dnf5 ] || [ ! -x /usr/bin/pkexec ]; then
    set_error "Required system tools (/usr/bin/rpm, /usr/bin/dnf5, /usr/bin/pkexec) are missing."
    plog "ERROR: $err_detail"
    relaunch_after_failure
    exit 1
fi
if [ -z "${XDG_RUNTIME_DIR:-}" ]; then
    set_error "XDG_RUNTIME_DIR is not set."
    plog "ERROR: $err_detail"
    relaunch_after_failure
    exit 1
fi
exec 9>"$XDG_RUNTIME_DIR/quasar-rpm-update.lock"
if ! /usr/bin/flock -n 9; then
    plog "ERROR: Failed to acquire flock on $XDG_RUNTIME_DIR/quasar-rpm-update.lock (another update running)."
    plog "=== END OF UPDATE PROTOCOL (STATUS=LOCKED) ==="
    exit 1
fi
plog "Acquired flock on $XDG_RUNTIME_DIR/quasar-rpm-update.lock"

current_before=$(installed)
plog "Installed RPM before update: '${current_before:-none}' (expected: 'quasar-terminal 0 $old x86_64')"
if [ "$current_before" != "quasar-terminal 0 $old x86_64" ]; then
    set_error "Installed RPM mismatch: expected 'quasar-terminal 0 $old x86_64', found '${current_before:-none}'."
    plog "ERROR: $err_detail"
    relaunch_after_failure
    exit 1
fi

if ! verify_sha256 "$stage/candidate.rpm" "$candidate_sha256"; then
    set_error "Candidate RPM SHA-256 verification failed before installation."
    plog "ERROR: $err_detail"
    relaunch_after_failure
    exit 1
fi
wait_parent
if [ "$action" = "downgrade" ]; then
    dnf downgrade "$stage/candidate.rpm"
else
    dnf upgrade "$stage/candidate.rpm"
fi
dnf_rc=$?
log_valid_state "$new"
if [ "$dnf_rc" -eq 0 ] && valid "$new"; then
    plog "Post-install validation passed for $new; launching $exe"
    plog "=== END OF UPDATE PROTOCOL (STATUS=SUCCESS_LAUNCHING) ==="
    start_app "$exe"
    child=$!
    /usr/bin/sleep 2
    if kill -0 "$child" 2>/dev/null; then
        exit 0
    fi
    wait "$child"
    child_rc=$?
    if [ "$child_rc" -eq 0 ]; then
        exit 0
    fi
    set_error "Updated QUASAR $new exited immediately after launch (exit $child_rc)."
    plog "ERROR: $err_detail"
fi
if [ "$dnf_rc" -eq 126 ] && valid "$old"; then
    plog "pkexec returned 126 (user dismissed authorization) and old version $old is intact."
    relaunch_after_cancel
    exit 0
fi
if [ "$dnf_rc" -ne 0 ]; then
    log_tail=$(read_dnf_log)
    if [ "$dnf_rc" -eq 127 ]; then
        set_error "pkexec/polkit authorization failed (exit 127). ${log_tail}"
    elif [ -n "$log_tail" ]; then
        set_error "dnf5 $action failed (exit $dnf_rc): ${log_tail}"
    else
        set_error "dnf5 $action failed (exit $dnf_rc)."
    fi
else
    verify_out=$(LC_ALL=C LANG=C LANGUAGE= /usr/bin/rpm -V --nomtime --nocontexts --nocaps quasar-terminal 2>&1 | /usr/bin/tail -c 800)
    if [ -n "$verify_out" ]; then
        set_error "RPM verification failed after dnf5 $action (installed: $(installed)): ${verify_out}"
    else
        set_error "RPM verification failed after dnf5 $action (installed: $(installed))."
    fi
fi
plog "Failure summary: $err_detail"

log_valid_state "$old"
if ! valid "$old"; then
    plog "Old version $old is NOT valid; attempting rollback using recovery.rpm"
    if verify_sha256 "$stage/recovery.rpm" "$recovery_sha256"; then
        current=$(installed)
        plog "Rollback current installed state: '${current:-none}'"
        case "$current" in
            "quasar-terminal 0 $old x86_64") dnf reinstall "$stage/recovery.rpm" ;;
            "quasar-terminal 0 $new x86_64")
                if [ "$action" = "downgrade" ]; then
                    dnf upgrade "$stage/recovery.rpm"
                else
                    dnf downgrade "$stage/recovery.rpm"
                fi
                ;;
            "") dnf install "$stage/recovery.rpm" ;;
            *)
                dnf remove --duplicates || true
                if ! valid "$old"; then
                    dnf reinstall "$stage/recovery.rpm" || dnf upgrade "$stage/recovery.rpm" || dnf downgrade "$stage/recovery.rpm" || dnf install "$stage/recovery.rpm"
                fi
                ;;
        esac
    else
        plog "Rollback skipped: recovery.rpm missing or SHA-256 mismatch."
    fi
    log_valid_state "$old"
    if ! valid "$old"; then
        plog "Rollback FAILED: keeping staging directory $stage for recovery."
        keep=1
    else
        plog "Rollback SUCCEEDED: old version $old restored."
    fi
else
    plog "Old version $old is still valid; no rollback needed."
fi
relaunch_after_failure
exit 1
