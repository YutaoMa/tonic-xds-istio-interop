mod discovery;
mod greeter;
mod mtls;
mod routing;

use std::error::Error;
use tonic_xds::{XdsChannelBuilder, XdsChannelConfig, XdsChannelGrpc, XdsUri};

type TestResult<T> = Result<T, Box<dyn Error>>;

fn xds_channel(target: &str) -> TestResult<XdsChannelGrpc> {
    Ok(
        XdsChannelBuilder::new(XdsChannelConfig::new(XdsUri::parse(target)?))
            .build_grpc_channel()?,
    )
}
