use std::time::{Duration, SystemTime, UNIX_EPOCH};

use envoy_types::pb::envoy::{
    admin::v3::ClientResourceStatus, config::cluster::v3::Cluster,
    config::core::v3::RoutingPriority,
};
use prost::{Message, Name};
use tokio::time::timeout;
use tonic::{Code, Request, Status, metadata::MetadataValue};
use tonic_xds::testutil::proto::helloworld::{HelloRequest, greeter_client::GreeterClient};

use crate::{
    TestResult, csds,
    greeter::{RPC_TIMEOUT, wait_for_endpoints},
    xds_channel,
};

const LIMITED_CLUSTER: &str = "outbound|50051||breaker-greeter.xds-test.svc.cluster.local";

#[tokio::test]
#[ignore = "requires the grpc-agent bootstrap and a greeter cluster with a circuit breaker in Kind"]
async fn excess_call_is_local() -> TestResult<()> {
    let target = std::env::var("BREAKER_XDS_TARGET")?;
    let channel = xds_channel(&target)?;
    let mut snapshots = channel.xds_config();
    channel.connect();
    wait_for_endpoints(&mut snapshots, "one shared breaker greeter", |eps| {
        eps.len() == 1
    })
    .await?;
    let mut client = GreeterClient::new(channel);
    let run = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let id = format!("breaker-{run}");
    let gate = |action: &'static str| {
        let mut request = Request::new(HelloRequest { name: id.clone() });
        request
            .metadata_mut()
            .insert("x-greeter-gate", MetadataValue::from_static(action));
        request
    };
    let control = |action| {
        let mut request = gate(action);
        request
            .metadata_mut()
            .insert("x-greeter-control", MetadataValue::from_static("true"));
        request
    };

    let mut holder = client.clone();
    let (held, status) = timeout(Duration::from_secs(15), async {
        tokio::try_join!(holder.say_hello(gate("hold")), async {
            client.say_hello(control("wait-held")).await?;
            // Release is single-use: if the excess RPC reached the greeter,
            // it would consume the release and the control RPC could not succeed.
            let status = client
                .say_hello(gate("release"))
                .await
                .expect_err("the excess RPC reached the greeter and released the hold");
            client.say_hello(control("release")).await?;
            Ok::<_, Status>(status)
        })
    })
    .await
    .map_err(|_| "timed out waiting for the held call and its release")??;
    assert_eq!(status.code(), Code::Unavailable, "{status}");
    assert!(
        status.message().contains("circuit breaker") && status.message().contains(LIMITED_CLUSTER),
        "expected the client breaker for {LIMITED_CLUSTER}, got {status}"
    );
    assert_eq!(held.into_inner().message, format!("v1: Hello, {id}"));

    let reply = timeout(
        RPC_TIMEOUT,
        client.say_hello(HelloRequest {
            name: "after-release".into(),
        }),
    )
    .await??;
    assert_eq!(reply.into_inner().message, "v1: Hello, after-release");
    assert_cds_limit(&target).await
}

async fn assert_cds_limit(target: &str) -> TestResult<()> {
    let config = csds::client_config(target, Default::default()).await?;
    let type_url = Cluster::type_url();
    let resource = config
        .generic_xds_configs
        .into_iter()
        .find(|r| r.type_url == type_url && r.name == LIMITED_CLUSTER)
        .ok_or_else(|| format!("CSDS has no CDS resource for {LIMITED_CLUSTER}"))?;
    assert_eq!(resource.client_status(), ClientResourceStatus::Acked);
    let contents = resource
        .xds_config
        .ok_or("CSDS omitted the limited cluster")?;
    let cluster = Cluster::decode(contents.value.as_slice())?;
    let max_requests = cluster
        .circuit_breakers
        .into_iter()
        .flat_map(|cb| cb.thresholds)
        .find(|t| t.priority == RoutingPriority::Default as i32)
        .and_then(|t| t.max_requests)
        .map(|limit| limit.value);
    assert_eq!(
        max_requests,
        Some(1),
        "{LIMITED_CLUSTER}: DEFAULT max_requests"
    );
    Ok(())
}
