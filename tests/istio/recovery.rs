#[cfg(unix)]
mod ads_relay;

use std::time::Duration;

use envoy_types::pb::envoy::admin::v3::ClientResourceStatus;
use envoy_types::pb::envoy::config::cluster::v3::cluster::LbPolicy;
use envoy_types::pb::envoy::service::status::v3::client_config::GenericXdsConfig;
use serde_json::json;
use tokio::time::{Instant, sleep};
use tonic_xds::XdsChannelGrpc;
use tonic_xds::testutil::proto::helloworld::greeter_client::GreeterClient;

use crate::{TestResult, csds, greeter::greeter_ip, mesh, xds_channel};

const CDS_TYPE: &str = "type.googleapis.com/envoy.config.cluster.v3.Cluster";
const CLUSTER: &str = "outbound|50051||recovery-greeter.xds-test.svc.cluster.local";

#[cfg(unix)]
#[tokio::test]
#[ignore = "requires the grpc-agent Unix socket and a mutable greeter route in Kind"]
async fn ads_reconnect() -> TestResult<()> {
    use crate::routing::observe_subset;
    use tonic_xds::{XdsChannelBuilder, XdsChannelConfig, XdsUri};

    let target = std::env::var("RECONNECT_XDS_TARGET")?;
    let routes = mesh::istio_api("VirtualService")?;
    let set = |subset| mesh::set_route_subset(&routes, "reconnect-greeter", subset);
    set("v1").await?;
    let (relay, bootstrap) = ads_relay::AdsRelay::from_agent()?;
    let config = XdsChannelConfig::new(XdsUri::parse(&target)?).with_bootstrap(bootstrap);
    let channel = XdsChannelBuilder::new(config).build_grpc_channel()?;
    channel.connect();
    let mut client = GreeterClient::new(channel);
    relay
        .forward_until("initial", observe_subset(&mut client, "v1"))
        .await?;

    let recovery = async {
        // Change the route with ADS disconnected. Cached v1 must still serve;
        // only a new ADS connection can deliver the route to v2.
        set("v2").await?;
        observe_subset(&mut client, "v1").await?;
        relay
            .forward_until("replacement", observe_subset(&mut client, "v2"))
            .await
    }
    .await;
    if let Err(err) = set("v1").await {
        return Err(
            format!("restoring reconnect-greeter to v1: {err}; recovery={recovery:?}").into(),
        );
    }
    recovery
}

#[tokio::test]
#[ignore = "requires the grpc-agent bootstrap and a mutable greeter DestinationRule in Kind"]
async fn nack_keeps_last_good() -> TestResult<()> {
    let target = std::env::var("RECOVERY_XDS_TARGET")?;
    let rules = mesh::istio_api("DestinationRule")?;
    let set_policy = |policy| {
        mesh::replace_field(
            &rules,
            "recovery-greeter",
            "/spec/trafficPolicy/loadBalancer",
            policy,
        )
    };
    let round_robin = json!({"simple": "ROUND_ROBIN"});
    set_policy(round_robin.clone()).await?;

    let channel = xds_channel(&target)?;
    channel.connect();
    let mut client = GreeterClient::new(channel);
    let good = wait_for_cds(&target, ClientResourceStatus::Acked, None).await?;
    assert!(
        !good.version_info.is_empty(),
        "baseline CDS has no accepted version"
    );
    assert!(
        good.xds_config
            .as_ref()
            .is_some_and(|c| c.type_url == CDS_TYPE && !c.value.is_empty()),
        "baseline CDS has no accepted cluster"
    );
    greeter_ip(&mut client, "before-nack").await?;

    let rejected = async {
        set_policy(json!({"consistentHash": {
            "httpHeaderName": "x-recovery-key",
            "maglev": {"tableSize": 65_537},
        }}))
        .await?;
        wait_for_cds(&target, ClientResourceStatus::Nacked, Some(&mut client)).await
    }
    .await;

    // Restore before propagating a failed observation or asserting on the captured NACK.
    if let Err(err) = set_policy(round_robin).await {
        return Err(format!(
            "restoring round-robin: {err}; NACK phase error: {:?}",
            rejected.as_ref().err()
        )
        .into());
    }
    let rejected = rejected?;
    let failure = rejected
        .error_state
        .as_ref()
        .ok_or("NACK has no error state")?;
    let reason = format!(
        "unsupported load balancing policy: {}",
        LbPolicy::Maglev as i32
    );
    assert!(
        failure.details.contains(&reason),
        "unexpected CDS rejection: {}",
        failure.details
    );
    assert!(
        !failure.version_info.is_empty(),
        "NACK has no rejected version"
    );
    assert_ne!(
        failure.version_info, good.version_info,
        "NACK did not identify a new update"
    );
    assert_eq!(
        rejected.version_info, good.version_info,
        "NACK replaced the accepted version"
    );
    assert!(
        rejected.xds_config == good.xds_config,
        "NACK changed the cached cluster"
    );

    let recovered = wait_for_cds(&target, ClientResourceStatus::Acked, Some(&mut client)).await?;
    assert!(
        recovered.error_state.is_none(),
        "ACK did not clear the NACK: {:?}",
        recovered.error_state
    );
    assert!(
        !recovered.version_info.is_empty(),
        "corrected CDS has no accepted version"
    );
    assert_ne!(
        recovered.version_info, good.version_info,
        "stale baseline ACK"
    );
    assert_ne!(
        recovered.version_info, failure.version_info,
        "ACK for rejected version"
    );
    Ok(())
}

async fn wait_for_cds(
    target: &str,
    expected: ClientResourceStatus,
    mut live_client: Option<&mut GreeterClient<XdsChannelGrpc>>,
) -> TestResult<GenericXdsConfig> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let config = csds::client_config(target, Default::default()).await?;
        let cluster = config
            .generic_xds_configs
            .into_iter()
            .find(|r| r.type_url == CDS_TYPE && r.name == CLUSTER);
        // Once traffic is established, every poll (including the matching one) must serve an RPC.
        if let Some(client) = live_client.as_deref_mut() {
            greeter_ip(client, "during-cds-update")
                .await
                .map_err(|err| format!("greeter RPC while waiting for {expected:?}: {err}"))?;
        }
        match cluster {
            Some(cds) if cds.client_status() == expected => return Ok(cds),
            last if Instant::now() >= deadline => {
                let last = last.map(|r| {
                    (
                        r.client_status(),
                        r.version_info,
                        r.error_state.map(|e| e.details),
                    )
                });
                return Err(format!(
                    "timed out waiting for {expected:?} on {CLUSTER}; last CDS state: {last:?}"
                )
                .into());
            }
            _ => sleep(Duration::from_millis(100)).await,
        }
    }
}
