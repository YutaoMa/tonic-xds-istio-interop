use std::time::Duration;

use kube::api::{ApiResource, DynamicObject, GroupVersionKind, Patch, PatchParams};
use kube::{Api, Client, Config};
use serde_json::json;
use tokio::time::{sleep, timeout};
use tonic::Request;
use tonic_xds::testutil::proto::helloworld::{HelloRequest, greeter_client::GreeterClient};
use tonic_xds::{CacheWatch, XdsChannelGrpc, XdsConfigResult};

use crate::{TestResult, xds_channel};

const ROUTE_TIMEOUT: Duration = Duration::from_secs(25);

#[tokio::test]
#[ignore = "requires the grpc-agent bootstrap and routed greeters in Kind"]
async fn header_selects_subset() -> TestResult<()> {
    let target = std::env::var("ROUTING_XDS_TARGET")?;
    let mut client = GreeterClient::new(xds_channel(&target)?);

    for (header, expected) in [
        (None, "v1"),
        (Some("v2"), "v2"),
        (Some("v2-preview"), "v1"),
        (None, "v1"),
        (Some("v2"), "v2"),
    ] {
        let mut request = Request::new(HelloRequest {
            name: "routing".into(),
        });
        if let Some(value) = header {
            request
                .metadata_mut()
                .insert("x-greeter-version", value.parse()?);
        }
        let reply = timeout(Duration::from_secs(20), client.say_hello(request))
            .await
            .map_err(|_| format!("timed out calling {target} with x-greeter-version={header:?}"))??
            .into_inner();
        assert_eq!(
            reply.message,
            format!("{expected}: Hello, routing"),
            "x-greeter-version={header:?}"
        );
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires the grpc-agent bootstrap and a mutable greeter route in Kind"]
async fn live_route_update() -> TestResult<()> {
    let target = std::env::var("LIVE_ROUTE_XDS_TARGET")?;
    let kube = Client::try_from(Config::incluster()?)?;
    let resource = ApiResource::from_gvk(&GroupVersionKind::gvk(
        "networking.istio.io",
        "v1beta1",
        "VirtualService",
    ));
    let routes = Api::default_namespaced_with(kube, &resource);

    // Reset first so an interrupted run cannot leave the next one starting on v2.
    set_live_subset(&routes, "v1").await?;
    let channel = xds_channel(&target)?;
    let mut client = GreeterClient::new(channel.clone());
    observe_subset(&mut client, "v1").await?;
    let mut snapshots = channel.xds_config();
    let initial = changed_cluster(&mut snapshots, None).await?;

    let (update, traffic, config) = tokio::join!(
        set_live_subset(&routes, "v2"),
        observe_subset(&mut client, "v2"),
        changed_cluster(&mut snapshots, Some(&initial)),
    );
    if let Err(err) = set_live_subset(&routes, "v1").await {
        return Err(format!(
            "restoring live-greeter to v1: {err}; update={update:?}, traffic={traffic:?}, config={config:?}"
        )
        .into());
    }
    update?;
    traffic?;
    config?;
    Ok(())
}

async fn set_live_subset(routes: &Api<DynamicObject>, subset: &str) -> TestResult<()> {
    let patch = Patch::<()>::Json(serde_json::from_value(json!([{
        "op": "replace",
        "path": "/spec/http/0/route/0/destination/subset",
        "value": subset,
    }]))?);
    timeout(
        Duration::from_secs(5),
        routes.patch("live-greeter", &PatchParams::default(), &patch),
    )
    .await
    .map_err(|_| format!("timed out setting live-greeter to {subset}"))?
    .map_err(|err| format!("setting live-greeter to {subset}: {err}"))?;
    Ok(())
}

async fn changed_cluster(
    snapshots: &mut CacheWatch<XdsConfigResult>,
    previous: Option<&str>,
) -> TestResult<String> {
    timeout(ROUTE_TIMEOUT, async {
        while let Some(snapshot) = snapshots.next().await {
            let snapshot = snapshot?;
            let mut clusters = snapshot.clusters();
            let (name, cluster) = clusters.next().ok_or("live route has no cluster")?;
            if clusters.next().is_some() {
                return Err("live route referenced more than one cluster".into());
            }
            let cluster = cluster.map_err(|err| format!("{name}: {err}"))?;
            if !cluster
                .endpoints()
                .is_some_and(|mut eps| eps.next().is_some())
            {
                return Err(format!(
                    "{name} has no healthy endpoint: {:?}",
                    cluster.resolution_note()
                )
                .into());
            }
            if Some(name) != previous {
                return Ok(name.to_owned());
            }
        }
        Err("live route config watch closed".into())
    })
    .await
    .map_err(|_| format!("timed out waiting for a ready cluster different from {previous:?}"))?
}

async fn observe_subset(
    client: &mut GreeterClient<XdsChannelGrpc>,
    expected: &str,
) -> TestResult<()> {
    timeout(ROUTE_TIMEOUT, async {
        let mut consecutive = 0;
        loop {
            let reply = timeout(
                Duration::from_secs(5),
                client.say_hello(HelloRequest {
                    name: "live-route".into(),
                }),
            )
            .await
            .map_err(|_| format!("SayHello timed out while waiting for {expected}"))??
            .into_inner();
            let actual = match reply.message.as_str() {
                "v1: Hello, live-route" => "v1",
                "v2: Hello, live-route" => "v2",
                other => return Err(format!("unexpected live-greeter reply: {other}").into()),
            };
            if actual == expected {
                consecutive += 1;
                if consecutive == 3 {
                    return Ok(());
                }
            } else if consecutive != 0 {
                return Err(
                    format!("route reverted to {actual} after a reply from {expected}").into(),
                );
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .map_err(|_| format!("live-greeter did not converge to {expected}"))?
}
