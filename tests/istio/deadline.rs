use std::time::Duration;

use tokio::time::{Instant, timeout};
use tonic::{Code, Request};
use tonic_xds::testutil::proto::helloworld::{HelloRequest, greeter_client::GreeterClient};

use crate::{TestResult, greeter::wait_for_endpoints, xds_channel};

const ROUTE_TIMEOUT: Duration = Duration::from_secs(3); // k8s/deadline-greeter.yaml
const LONG_CALLER: Duration = Duration::from_secs(9);
const WATCHDOG: Duration = Duration::from_secs(12);
const SHORT_DELAY_MS: u16 = 1_500;

#[tokio::test]
#[ignore = "requires the grpc-agent bootstrap and a greeter route with an Istio timeout in Kind"]
async fn shorter_deadline_wins() -> TestResult<()> {
    let channel = xds_channel(&std::env::var("DEADLINE_XDS_TARGET")?)?;
    let mut snapshots = channel.xds_config();
    channel.connect();
    wait_for_endpoints(&mut snapshots, "a deadline greeter", |eps| !eps.is_empty()).await?;
    let mut client = GreeterClient::new(channel);

    let control = delayed_request("control", SHORT_DELAY_MS, LONG_CALLER);
    let reply = timeout(WATCHDOG, client.say_hello(control)).await??;
    assert_eq!(reply.into_inner().message, "v1: Hello, control");

    // Each delay falls between the two deadlines: ignoring the shorter one would let the RPC succeed.
    for (name, delay_ms, caller) in [
        ("route-first", 6_000, LONG_CALLER),
        ("caller-first", SHORT_DELAY_MS, Duration::from_millis(500)),
    ] {
        let request = delayed_request(name, delay_ms, caller);
        let start = Instant::now();
        let result = timeout(WATCHDOG, client.say_hello(request))
            .await
            .map_err(|_| format!("{name}: harness watchdog fired instead of an RPC deadline"))?;
        let elapsed = start.elapsed();
        let status = result.err().ok_or_else(|| {
            format!("{name}: RPC succeeded after {elapsed:?}; route={ROUTE_TIMEOUT:?}, caller={caller:?}")
        })?;
        assert_eq!(status.code(), Code::DeadlineExceeded, "{name}: {status}");

        let expected = ROUTE_TIMEOUT.min(caller);
        let window = expected - Duration::from_millis(100)..expected + Duration::from_millis(1500);
        assert!(
            window.contains(&elapsed),
            "{name}: DEADLINE_EXCEEDED after {elapsed:?}, expected {window:?} (route={ROUTE_TIMEOUT:?}, caller={caller:?})"
        );
    }
    Ok(())
}

fn delayed_request(name: &str, delay_ms: u16, caller: Duration) -> Request<HelloRequest> {
    let mut request = Request::new(HelloRequest { name: name.into() });
    request
        .metadata_mut()
        .insert("x-greeter-delay-ms", delay_ms.into());
    request.set_timeout(caller);
    request
}
