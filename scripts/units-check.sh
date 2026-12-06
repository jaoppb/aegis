#!/usr/bin/env bash
# Verify the systemd units in a directory with `systemd-analyze verify`, in a scratch root that holds
# stand-ins for the programs and units they name. Any verify output (a warning such as an unknown key) fails.
# Usage: units-check.sh <units-dir>
set -euo pipefail

if [[ $# -ne 1 || ! -d "$1" ]]; then
    echo "usage: units-check.sh <units-dir>" >&2
    exit 2
fi

root="$(mktemp -d)"
trap 'rm -rf "${root}"' EXIT
mkdir -p "${root}/usr/bin" "${root}/etc/systemd/system" "${root}/etc/aegis"
for program in docker aegis-agent aegis-controller; do
    printf '#!/bin/sh\n' >"${root}/usr/bin/${program}"
    chmod +x "${root}/usr/bin/${program}"
done
for unit in docker tailscaled; do
    printf '[Service]\nExecStart=/usr/bin/docker\n' >"${root}/etc/systemd/system/${unit}.service"
done
cp "$1"/*.service "${root}/etc/systemd/system/"

status=0
output="$(systemd-analyze verify --root="${root}" --man=no "${root}"/etc/systemd/system/aegis-*.service 2>&1)" || status=$?
if [[ -n "${output}" ]]; then
    printf '%s\n' "${output}" >&2
    exit 1
fi
exit "${status}"
