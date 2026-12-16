use k8s_openapi::api::apps::v1::Deployment;
use kube::{Api, Client, Config};
use tokio::time::timeout;
use tonic_xds::testutil::proto::helloworld::greeter_client::GreeterClient;

use crate::greeter::{RPC_TIMEOUT, greeter_ip, wait_for_endpoints};
use crate::{TestResult, xds_channel};

#[tokio::test]
#[ignore = "requires the grpc-agent bootstrap and discovery greeter in Kind"]
async fn endpoint_replacement() -> TestResult<()> {
    let deployments: Api<Deployment> =
        Api::default_namespaced(Client::try_from(Config::incluster()?)?);
    let channel = xds_channel(&std::env::var("DISCOVERY_XDS_TARGET")?)?;
    let mut snapshots = channel.xds_config();
    let mut client = GreeterClient::new(channel);

    let initial =
        wait_for_endpoints(&mut snapshots, "one initial greeter", |eps| eps.len() == 1).await?;
    let old_ip = greeter_ip(&mut client, "before-rollout").await?;
    assert!(
        initial.iter().any(|addr| addr.ip() == old_ip),
        "reply from {old_ip}, EDS has {initial:?}"
    );

    timeout(RPC_TIMEOUT, deployments.restart("discovery-greeter"))
        .await
        .map_err(|_| "timed out restarting discovery-greeter")??;

    // Both pods can be ready during the rollout; do not start checking traffic until the old one is gone from EDS.
    let replacement = wait_for_endpoints(
        &mut snapshots,
        &format!("a single replacement for {old_ip}"),
        |eps| eps.len() == 1 && eps.iter().all(|addr| addr.ip() != old_ip),
    )
    .await?;
    for i in 0..10 {
        let ip = greeter_ip(&mut client, &format!("after-rollout-{i}")).await?;
        assert!(
            replacement.iter().any(|addr| addr.ip() == ip),
            "reply from {ip} after {old_ip} was removed; EDS has {replacement:?}"
        );
    }
    Ok(())
}
