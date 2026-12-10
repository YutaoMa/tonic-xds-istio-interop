use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use tokio::time::{Instant, timeout, timeout_at};
use tonic_xds::testutil::proto::helloworld::{HelloRequest, greeter_client::GreeterClient};
use tonic_xds::{CacheWatch, XdsChannelGrpc, XdsConfigResult};

use crate::TestResult;

pub(super) const RPC_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) async fn greeter_ip(
    client: &mut GreeterClient<XdsChannelGrpc>,
    name: &str,
) -> TestResult<IpAddr> {
    let reply = timeout(
        RPC_TIMEOUT,
        client.say_hello(HelloRequest { name: name.into() }),
    )
    .await??
    .into_inner()
    .message;
    Ok(reply
        .strip_suffix(&format!(": Hello, {name}"))
        .ok_or_else(|| format!("unexpected greeter reply: {reply}"))?
        .parse()?)
}

pub(super) async fn wait_for_endpoints(
    snapshots: &mut CacheWatch<XdsConfigResult>,
    expected: &str,
    matches: impl Fn(&BTreeSet<SocketAddr>) -> bool,
) -> TestResult<BTreeSet<SocketAddr>> {
    let deadline = Instant::now() + Duration::from_secs(45);
    let mut addresses = BTreeSet::new();
    loop {
        let snapshot = timeout_at(deadline, snapshots.next())
            .await
            .map_err(|_| {
                format!("timed out waiting for {expected}; last EDS endpoints: {addresses:?}")
            })?
            .ok_or("xDS config watch closed")??;
        addresses.clear();
        for (name, cluster) in snapshot.clusters() {
            let cluster = cluster.map_err(|e| format!("{name}: {e}"))?;
            let endpoints = cluster.endpoints().ok_or_else(|| {
                format!(
                    "{name} has no EDS resource: {:?}",
                    cluster.resolution_note()
                )
            })?;
            for endpoint in endpoints {
                addresses.insert(endpoint.address().to_string().parse()?);
            }
        }
        if matches(&addresses) {
            return Ok(addresses);
        }
    }
}
