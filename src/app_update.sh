#!/bin/sh
# Runs as the desktop user after QUASAR exits. Only DNF is elevated.
set -u
umask 077
unset QUASAR_UPDATE_FAILED QUASAR_UPDATE_RECOVERY QUASAR_UPDATE_CANCELLED QUASAR_UPDATE_ERROR
old=$1
new=$2
candidate_sha256=${3:-}
recovery_sha256=${4:-}
parent_pid=${5:-}
exe=/usr/bin/quasar-terminal
stage=$PWD
keep=0
err_detail=""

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
    if [ "$keep" -eq 1 ]; then
        start_app /usr/bin/env QUASAR_UPDATE_FAILED=1 QUASAR_UPDATE_RECOVERY="$stage" QUASAR_UPDATE_ERROR="$err_detail" "$stage/quasar-recovery"
    else
        start_app /usr/bin/env QUASAR_UPDATE_FAILED=1 QUASAR_UPDATE_ERROR="$err_detail" "$exe"
    fi
}

relaunch_after_cancel() {
    start_app /usr/bin/env QUASAR_UPDATE_CANCELLED=1 "$exe"
}

installed() {
    LC_ALL=C LANG=C LANGUAGE= /usr/bin/rpm -q --queryformat '%{NAME} %{EPOCHNUM} %{VERSION}-%{RELEASE} %{ARCH}\n' quasar-terminal 2>/dev/null
}

valid() {
    [ "$(installed)" = "quasar-terminal 0 $1 x86_64" ] &&
        [ -x "$exe" ] && LC_ALL=C LANG=C LANGUAGE= /usr/bin/rpm -V --nomtime --nocontexts --nocaps quasar-terminal >/dev/null 2>&1
}

wait_parent() {
    case "$parent_pid" in
        ''|*[!0-9]*) return 0 ;;
    esac
    i=0
    while [ "$i" -lt 150 ] && kill -0 "$parent_pid" 2>/dev/null; do
        /usr/bin/sleep 0.2
        i=$((i + 1))
    done
}

verify_sha256() {
    [ -n "$2" ] || return 1
    actual=$(LC_ALL=C LANG=C LANGUAGE= /usr/bin/sha256sum -- "$1" 2>/dev/null | /usr/bin/awk '{print $1}')
    [ "$actual" = "$2" ]
}

dnf() {
    /usr/bin/pkexec /usr/bin/dnf5 --disable-repo='*' --setopt=localpkg_gpgcheck=0 --assumeyes "$@" 9>&- >"$stage/dnf.log" 2>&1
}

read_dnf_log() {
    if [ -f "$stage/dnf.log" ]; then
        /usr/bin/tail -n 15 -- "$stage/dnf.log" 2>/dev/null | /usr/bin/tr '\r' ' ' | /usr/bin/tail -c 1600
    fi
}

if [ -z "${XDG_RUNTIME_DIR:-}" ]; then
    set_error "XDG_RUNTIME_DIR is not set."
    relaunch_after_failure
    exit 1
fi
exec 9>"$XDG_RUNTIME_DIR/quasar-rpm-update.lock"
if ! /usr/bin/flock -n 9; then
    exit 1
fi
current_before=$(installed)
if [ "$current_before" != "quasar-terminal 0 $old x86_64" ]; then
    set_error "Installed RPM mismatch: expected 'quasar-terminal 0 $old x86_64', found '${current_before:-none}'."
    relaunch_after_failure
    exit 1
fi

if ! verify_sha256 "$stage/candidate.rpm" "$candidate_sha256"; then
    set_error "Candidate RPM SHA-256 verification failed before installation."
    relaunch_after_failure
    exit 1
fi
wait_parent
dnf upgrade "$stage/candidate.rpm"
dnf_rc=$?
if [ "$dnf_rc" -eq 0 ] && valid "$new"; then
    start_app "$exe"
    child=$!
    /usr/bin/sleep 2
    if kill -0 "$child" 2>/dev/null || wait "$child"; then
        exit 0
    fi
    set_error "Upgraded QUASAR $new exited immediately after launch."
fi
if [ "$dnf_rc" -eq 126 ] && valid "$old"; then
    relaunch_after_cancel
    exit 0
fi
if [ "$dnf_rc" -ne 0 ]; then
    log_tail=$(read_dnf_log)
    if [ "$dnf_rc" -eq 127 ]; then
        set_error "pkexec/polkit authorization failed (exit 127). ${log_tail}"
    elif [ -n "$log_tail" ]; then
        set_error "dnf5 upgrade failed (exit $dnf_rc): ${log_tail}"
    else
        set_error "dnf5 upgrade failed (exit $dnf_rc)."
    fi
else
    verify_out=$(LC_ALL=C LANG=C LANGUAGE= /usr/bin/rpm -V --nomtime --nocontexts --nocaps quasar-terminal 2>&1 | /usr/bin/tail -c 800)
    if [ -n "$verify_out" ]; then
        set_error "RPM verification failed after dnf5 upgrade (installed: $(installed)): ${verify_out}"
    else
        set_error "RPM verification failed after dnf5 upgrade (installed: $(installed))."
    fi
fi

if ! valid "$old"; then
    if verify_sha256 "$stage/recovery.rpm" "$recovery_sha256"; then
        current=$(installed)
        case "$current" in
            "quasar-terminal 0 $old x86_64") dnf reinstall "$stage/recovery.rpm" ;;
            "quasar-terminal 0 $new x86_64") dnf downgrade "$stage/recovery.rpm" ;;
            "") dnf install "$stage/recovery.rpm" ;;
            *)
                dnf remove --duplicates || true
                if ! valid "$old"; then
                    dnf reinstall "$stage/recovery.rpm" || dnf downgrade "$stage/recovery.rpm" || dnf install "$stage/recovery.rpm"
                fi
                ;;
        esac
    fi
    if ! valid "$old"; then
        keep=1
    fi
fi
relaunch_after_failure
exit 1
