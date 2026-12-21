#!/usr/bin/env bash
set -euo pipefail

remote=(kubectl --context "kind-${CLUSTER_NAME:-xds-test}" -n xds-test exec
    deployment/tonic-xds-client -c tonic-xds-client --)

if [[ $# == 1 && $1 == --follow ]]; then
    exec "${remote[@]}" tonic-xds-client
fi
if [[ $# -ne 0 && ( $# -ne 2 || ( $1 != --exact && $1 != --skip ) ) ]]; then
    echo "Usage: $0 [--exact module::test | --skip module::test | --follow]" >&2
    exit 2
fi
# libtest otherwise exits successfully if the suite or selection is empty.
tests=$("${remote[@]}" istio-test --ignored --list "$@")
if ! grep -q ': test$' <<< "$tests"; then
    echo "No interop tests matched: ${*:-<all>}" >&2
    exit 2
fi
exec "${remote[@]}" timeout 120s istio-test --ignored --test-threads=1 "$@"
