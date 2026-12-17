use std::time::{SystemTime, UNIX_EPOCH};

use tokio::time::timeout;
use tonic::{Code, Request, metadata::MetadataValue};
use tonic_xds::testutil::proto::helloworld::{HelloRequest, greeter_client::GreeterClient};

use crate::{
    TestResult,
    greeter::{RPC_TIMEOUT, wait_for_endpoints},
    xds_channel,
};

#[tokio::test]
#[ignore = "requires the grpc-agent bootstrap and greeter retry routes in Kind"]
async fn unavailable_retries_once() -> TestResult<()> {
    let channel = xds_channel(&std::env::var("RETRY_XDS_TARGET")?)?;
    let mut snapshots = channel.xds_config();
    channel.connect();
    wait_for_endpoints(&mut snapshots, "one retry greeter", |eps| eps.len() == 1).await?;
    let mut client = GreeterClient::new(channel);
    let run = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();

    for (policy, expected_attempts) in [("enabled", 2), ("disabled", 1)] {
        let id = format!("retry-{run}-{policy}");
        let mut request = probe(&id, "fail-once");
        request
            .metadata_mut()
            .insert("x-greeter-retry", MetadataValue::from_static(policy));
        let result = timeout(RPC_TIMEOUT, client.say_hello(request))
            .await
            .map_err(|_| format!("timed out calling {id}"))?;

        let attempts: u32 = timeout(RPC_TIMEOUT, client.say_hello(probe(&id, "take-attempts")))
            .await
            .map_err(|_| format!("timed out reading attempts for {id}"))??
            .into_inner()
            .message
            .parse()?;
        assert_eq!(attempts, expected_attempts, "retry {policy} for {id}");
        if policy == "enabled" {
            assert_eq!(result?.into_inner().message, format!("v1: Hello, {id}"));
        } else {
            let error = result.expect_err("retry-disabled RPC unexpectedly succeeded");
            assert_eq!(error.code(), Code::Unavailable, "{error}");
        }
    }
    Ok(())
}

fn probe(id: &str, action: &'static str) -> Request<HelloRequest> {
    let mut request = Request::new(HelloRequest { name: id.into() });
    request
        .metadata_mut()
        .insert("x-greeter-probe", MetadataValue::from_static(action));
    request
}
