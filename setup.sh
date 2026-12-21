#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")"
CLUSTER_NAME="${CLUSTER_NAME:-xds-test}"
ISTIO_VERSION="${ISTIO_VERSION:-1.32.1}"
NODE_IMAGE="${KIND_NODE_IMAGE:-kindest/node:v1.36.4@sha256:099e049362a1526b2db71494e1947aae99bd16290d7c895f2b7ea312e3cbfaed}"
IMAGE=tonic-xds-istio-interop:alpha.6
k=(kubectl --context "kind-$CLUSTER_NAME")

die() { echo "$*" >&2; exit 1; }
[[ $# == 0 || ( $# == 1 && $1 == --skip-build ) ]] || die "Usage: $0 [--skip-build]"
for tool in docker kubectl kind istioctl; do
    command -v "$tool" >/dev/null || die "Required tool not found: $tool"
done
version=$(istioctl version --remote=false --short)
[[ "${version##* }" == "$ISTIO_VERSION" ]] || die "Expected istioctl $ISTIO_VERSION, found $version"

if ! kind get clusters | grep -Fxq -- "$CLUSTER_NAME"; then
    kind create cluster --name "$CLUSTER_NAME" --image "$NODE_IMAGE" --wait 120s
fi
"${k[@]}" cluster-info >/dev/null
istioctl --context "kind-$CLUSTER_NAME" install --set profile=minimal --set "tag=$ISTIO_VERSION" -y
"${k[@]}" -n istio-system rollout status deployment/istiod --timeout=120s

if [[ $# == 0 ]]; then
    docker build -t "$IMAGE" .
fi
kind load docker-image "$IMAGE" --name "$CLUSTER_NAME"

"${k[@]}" apply -f k8s/namespace.yaml
"${k[@]}" apply -f k8s/peer-authentication.yaml -f k8s/destination-rule.yaml \
    -f k8s/routed-greeter.yaml -f k8s/header-routing.yaml -f k8s/live-route.yaml \
    -f k8s/reconnect-greeter.yaml \
    -f k8s/greeter.yaml -f k8s/discovery-greeter.yaml -f k8s/recovery-greeter.yaml \
    -f k8s/retry-greeter.yaml -f k8s/deadline-greeter.yaml -f k8s/breaker-greeter.yaml \
    -f k8s/tonic-xds-client.yaml
# A rebuild may have reused the same local image tag.
deployments=(deployment/greeter deployment/discovery-greeter deployment/routed-greeter-v1
    deployment/routed-greeter-v2 deployment/tonic-xds-client)
"${k[@]}" -n xds-test rollout restart "${deployments[@]}"
for deployment in "${deployments[@]}"; do
    "${k[@]}" -n xds-test rollout status "$deployment" --timeout=180s
done
echo "Ready on kind-$CLUSTER_NAME. Run ./run-test.sh."
