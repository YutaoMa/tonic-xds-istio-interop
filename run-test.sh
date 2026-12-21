#!/usr/bin/env bash
set -euo pipefail

remote=(kubectl --context "kind-${CLUSTER_NAME:-xds-test}" -n xds-test exec
    deployment/tonic-xds-client -c tonic-xds-client --)

if [[ $# == 1 && $1 == --follow ]]; then
    exec "${remote[@]}" tonic-xds-client
fi
valid_selection() {
    if [[ ${1:-} == --exact ]]; then
        [[ $# == 2 && -n $2 && $2 != -* ]]
        return
    fi
    while (( $# )); do
        [[ $# -ge 2 && $1 == --skip && -n $2 && $2 != -* ]] || return 1
        shift 2
    done
}
if ! valid_selection "$@"; then
    echo "Usage: $0 [--exact module::test | --skip module::test [--skip module::test ...] | --follow]" >&2
    exit 2
fi
# libtest otherwise exits successfully if the suite or selection is empty.
tests=$("${remote[@]}" istio-test --ignored --list "$@")
if ! grep -q ': test$' <<< "$tests"; then
    echo "No interop tests matched: ${*:-<all>}" >&2
    exit 2
fi
exec "${remote[@]}" timeout 120s istio-test --ignored --test-threads=1 "$@"
