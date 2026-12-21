mod circuit_breaking;
mod csds;
mod deadline;
mod discovery;
mod greeter;
mod mesh;
mod mtls;
mod recovery;
mod retry;
mod routing;
mod tls;

use std::error::Error;
use tonic_xds::{XdsChannelBuilder, XdsChannelConfig, XdsChannelGrpc, XdsUri};

type TestResult<T> = Result<T, Box<dyn Error>>;

fn xds_channel(target: &str) -> TestResult<XdsChannelGrpc> {
    Ok(
        XdsChannelBuilder::new(XdsChannelConfig::new(XdsUri::parse(target)?))
            .build_grpc_channel()?,
    )
}
