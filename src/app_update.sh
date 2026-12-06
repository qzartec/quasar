#!/bin/sh
# Runs as the desktop user after QUASAR exits. Only DNF is elevated.
set -u
umask 077
unset QUASAR_UPDATE_FAILED QUASAR_UPDATE_RECOVERY QUASAR_UPDATE_CANCELLED
old=$1
new=$2
candidate_sha256=${3:-}
recovery_sha256=${4:-}
exe=/usr/bin/quasar-terminal
stage=$PWD
keep=0

cleanup() {
    if [ "$keep" -eq 0 ]; then
        /usr/bin/rm -f -- "$stage/candidate.rpm" "$stage/recovery.rpm" \
            "$stage/quasar-recovery" "$stage/update.sh"
        /usr/bin/rmdir -- "$stage"
    fi
}
trap cleanup EXIT

start_app() {
    (cd "${HOME:-/}" || cd /; exec "$@") 9>&- &
}

relaunch_after_failure() {
    if [ "$keep" -eq 1 ]; then
        QUASAR_UPDATE_FAILED=1 QUASAR_UPDATE_RECOVERY="$stage" start_app "$stage/quasar-recovery"
    else
        QUASAR_UPDATE_FAILED=1 start_app "$exe"
    fi
}

relaunch_after_cancel() {
    QUASAR_UPDATE_CANCELLED=1 start_app "$exe"
}

installed() {
    /usr/bin/rpm -q --queryformat '%{NAME} %{EPOCHNUM} %{VERSION}-%{RELEASE} %{ARCH}' quasar-terminal
}

valid() {
    [ "$(installed)" = "quasar-terminal 0 $1 x86_64" ] &&
        [ -x "$exe" ] && /usr/bin/rpm -V quasar-terminal
}

verify_sha256() {
    [ -n "$2" ] || return 1
    actual=$(/usr/bin/sha256sum -- "$1" 2>/dev/null | /usr/bin/awk '{print $1}')
    [ "$actual" = "$2" ]
}

dnf() {
    /usr/bin/pkexec /usr/bin/dnf5 --disable-repo='*' --assumeyes "$@" 9>&-
}

if [ -z "${XDG_RUNTIME_DIR:-}" ]; then
    relaunch_after_failure
    exit 1
fi
exec 9>"$XDG_RUNTIME_DIR/quasar-rpm-update.lock"
if ! /usr/bin/flock -n 9; then
    exit 1
fi
if [ "$(installed)" != "quasar-terminal 0 $old x86_64" ]; then
    relaunch_after_failure
    exit 1
fi

if ! verify_sha256 "$stage/candidate.rpm" "$candidate_sha256"; then
    relaunch_after_failure
    exit 1
fi
dnf upgrade "$stage/candidate.rpm"
dnf_rc=$?
if [ "$dnf_rc" -eq 0 ] && valid "$new"; then
    start_app "$exe"
    child=$!
    /usr/bin/sleep 2
    if kill -0 "$child" 2>/dev/null || wait "$child"; then
        exit 0
    fi
fi
if [ "$dnf_rc" -eq 126 ] && valid "$old"; then
    relaunch_after_cancel
    exit 0
fi

if ! valid "$old"; then
    if verify_sha256 "$stage/recovery.rpm" "$recovery_sha256"; then
        current=$(installed)
        case "$current" in
            "quasar-terminal 0 $old x86_64") dnf reinstall "$stage/recovery.rpm" ;;
            "quasar-terminal 0 $new x86_64") dnf downgrade "$stage/recovery.rpm" ;;
            "") dnf install "$stage/recovery.rpm" ;;
        esac
    fi
    if ! valid "$old"; then
        keep=1
    fi
fi
relaunch_after_failure
exit 1
