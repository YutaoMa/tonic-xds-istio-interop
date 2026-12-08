use std::collections::BTreeSet;
use std::error::Error;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use envoy_types::pb::envoy::admin::v3::ClientResourceStatus;
use envoy_types::pb::envoy::service::status::v3::{
    ClientStatusRequest, client_status_discovery_service_client::ClientStatusDiscoveryServiceClient,
};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tonic::transport::Endpoint;
use tonic_xds::testutil::proto::helloworld::{HelloRequest, greeter_client::GreeterClient};
use tonic_xds::{CsdsService, XdsChannelBuilder, XdsChannelConfig, XdsChannelGrpc, XdsUri};

type TestResult<T> = Result<T, Box<dyn Error>>;
const RPC_TIMEOUT: Duration = Duration::from_secs(5);

#[tokio::test]
#[ignore = "requires the grpc-agent bootstrap and STRICT greeter in Kind"]
async fn strict_greeter() -> TestResult<()> {
    let target = std::env::var("XDS_TARGET")?;
    let channel = XdsChannelBuilder::new(XdsChannelConfig::new(XdsUri::parse(&target)?))
        .build_grpc_channel()?;
    let endpoints = timeout(Duration::from_secs(45), greeter_endpoints(&channel))
        .await
        .map_err(|_| "timed out waiting for two healthy EDS endpoints")??;
    assert_acked(&target).await?;

    let mut client = GreeterClient::new(channel);
    let expected: BTreeSet<_> = endpoints.iter().map(SocketAddr::ip).collect();
    let mut seen = BTreeSet::new();
    for i in 0..100 {
        let name = format!("mtls-{i}");
        let reply = timeout(
            RPC_TIMEOUT,
            client.say_hello(HelloRequest { name: name.clone() }),
        )
        .await??
        .into_inner()
        .message;
        let ip: IpAddr = reply
            .strip_suffix(&format!(": Hello, {name}"))
            .ok_or_else(|| format!("unexpected greeter reply: {reply}"))?
            .parse()?;
        assert!(
            expected.contains(&ip),
            "reply from {ip}, EDS has {endpoints:?}"
        );
        seen.insert(ip);
        if seen == expected {
            break;
        }
    }
    assert_eq!(seen, expected, "not all greeter replicas answered over xDS");

    for addr in endpoints {
        // Do not mistake a DNS failure, closed port or timeout for mTLS enforcement.
        timeout(RPC_TIMEOUT, TcpStream::connect(addr)).await??;
        let plain = Endpoint::from_shared(format!("http://{addr}"))?.connect_lazy();
        let status = timeout(
            RPC_TIMEOUT,
            GreeterClient::new(plain).say_hello(HelloRequest {
                name: "plaintext".into(),
            }),
        )
        .await?
        .expect_err("STRICT greeter accepted a plaintext RPC");
        assert!(peer_disconnected(&status), "plaintext to {addr}: {status}");
    }
    Ok(())
}

// STRICT rejects the connection before gRPC can return an application status.
fn peer_disconnected(status: &tonic::Status) -> bool {
    let mut next = status.source();
    while let Some(cause) = next {
        if cause.downcast_ref::<io::Error>().is_some_and(|e| {
            matches!(
                e.kind(),
                io::ErrorKind::ConnectionReset
                    | io::ErrorKind::BrokenPipe
                    | io::ErrorKind::UnexpectedEof
            )
        }) {
            return true;
        }
        next = cause.source();
    }
    false
}

async fn greeter_endpoints(channel: &XdsChannelGrpc) -> TestResult<BTreeSet<SocketAddr>> {
    let mut snapshots = channel.xds_config();
    while let Some(snapshot) = snapshots.next().await {
        let snapshot = snapshot?;
        let mut addresses = BTreeSet::new();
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
        if addresses.len() == 2 {
            return Ok(addresses);
        }
    }
    Err("xDS config watch closed before both greeters were discovered".into())
}

async fn assert_acked(target: &str) -> TestResult<()> {
    let dump = ClientStatusDiscoveryServiceClient::new(CsdsService::new())
        .fetch_client_status(ClientStatusRequest {
            exclude_resource_contents: true,
            ..Default::default()
        })
        .await?
        .into_inner();
    let config = dump
        .config
        .iter()
        .find(|c| c.client_scope == target)
        .ok_or_else(|| format!("CSDS has no client for {target}"))?;
    let resources = &config.generic_xds_configs;
    for kind in [
        "envoy.config.listener.v3.Listener",
        "envoy.config.route.v3.RouteConfiguration",
        "envoy.config.cluster.v3.Cluster",
        "envoy.config.endpoint.v3.ClusterLoadAssignment",
    ] {
        let url = format!("type.googleapis.com/{kind}");
        let resource = resources
            .iter()
            .find(|r| r.type_url == url)
            .ok_or_else(|| format!("missing {kind} in CSDS for {target}: {resources:?}"))?;
        assert_eq!(
            resource.client_status(),
            ClientResourceStatus::Acked,
            "{resource:?}"
        );
        assert!(
            !resource.version_info.is_empty(),
            "no accepted version for {kind}"
        );
    }
    Ok(())
}
