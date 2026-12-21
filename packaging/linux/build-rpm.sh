#!/usr/bin/env bash
set -euo pipefail

project=$(cd -- "$(dirname -- "$0")/../.." && pwd -P)
cd -- "$project"
if [[ $(uname -s) != Linux ]] || ! ( . /etc/os-release; [[ $ID == fedora ]] ); then
    printf '%s\n' 'Run the Fedora RPM build on Fedora Linux.' >&2
    exit 1
fi

version=$(sed -nE 's/^version = "([0-9]+\.[0-9]+\.[0-9]+)"[[:space:]]*$/\1/p' Cargo.toml)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
cargo fetch --locked

mkdir -p target
topdir=$(mktemp -d "$project/target/fedora-rpm.XXXXXXXX")
mkdir -p "$topdir"/{BUILD,BUILDROOT,RPMS,SOURCES,SPECS,SRPMS}
name="quasar-terminal-$version"
mkdir "$topdir/$name"
cp -a Cargo.toml Cargo.lock LICENSE LICENSE.txt NOTICE AI-AGENT-GUIDE.md llms.txt build.rs assets locales packaging src crates vendor "$topdir/$name/"
tar -C "$topdir" -czf "$topdir/SOURCES/$name.tar.gz" "$name"

license_args=()
if [[ -n ${QUASAR_RPM_THIRD_PARTY:-} ]]; then
    third_party=$(realpath -- "$QUASAR_RPM_THIRD_PARTY")
    [[ -f $third_party ]]
    tar -tzf "$third_party" >/dev/null
    license_args=(--define "quasar_third_party $third_party")
fi
rpmbuild -bb --define "_topdir $topdir" --define "quasar_version $version" \
    --define "quasar_target_dir $topdir/cargo-target" \
    "${license_args[@]}" \
    packaging/linux/quasar-terminal.spec
find "$topdir/RPMS" -type f -name "$name-*.rpm" -print
