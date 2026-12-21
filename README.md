# tonic-xds Istio interop harness

Rust integration tests for a proxyless `tonic-xds` client against Istio's xDS
control plane (`istiod`) in a local Kind cluster.

## Run in Kind

Start Docker and put `kind`, `kubectl`, and `istioctl` on `PATH`. Use the
`istioctl` version specified in [`setup.sh`](setup.sh).

```bash
./setup.sh     # create the cluster, build the image, and deploy the workloads
./run-test.sh  # run the suite
./teardown.sh  # delete the cluster
```

To run one test, list the names with `cargo test --locked --test istio -- --list`,
then use `./run-test.sh --exact <name>` while the cluster is running.
Use `./run-test.sh --skip <name>` to exclude a case; repeat `--skip` to exclude more.
`./run-test.sh --follow` starts the interactive greeter client for debugging.

Pull request runs skip the ADS reconnect and direct ADS TLS cases. The local
suite and manually dispatched CI runs include both.

Set `CLUSTER_NAME` for all three scripts to use a name other than `xds-test`.
Use `./setup.sh --skip-build` to reuse a locally built image.

## How it works

The Docker image contains the Cargo integration test binary. `run-test.sh`
runs it serially inside the client pod and returns its exit status. Istio's
`grpc-agent` supplies the xDS bootstrap, local ADS socket, and workload
credentials. The Rust client connects directly to the greeter replicas, whose
inbound Envoy sidecars enforce mTLS. `tls::direct_ads_validates_ca` instead
connects directly to istiod: the mesh CA allows greeter discovery, while a
fresh client using the Kubernetes API CA receives no listener.
Ordinary `cargo test` on the host skips the cluster-only tests.
