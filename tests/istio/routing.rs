use std::time::Duration;

use tokio::time::timeout;
use tonic::Request;
use tonic_xds::testutil::proto::helloworld::{HelloRequest, greeter_client::GreeterClient};

use crate::{TestResult, xds_channel};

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
