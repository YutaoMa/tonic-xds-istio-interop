use envoy_types::pb::envoy::service::status::v3::{
    ClientConfig, ClientStatusRequest,
    client_status_discovery_service_client::ClientStatusDiscoveryServiceClient,
};
use tokio::time::timeout;
use tonic_xds::CsdsService;

use crate::{TestResult, greeter::RPC_TIMEOUT};

pub(super) async fn client_config(
    target: &str,
    request: ClientStatusRequest,
) -> TestResult<ClientConfig> {
    let mut csds = ClientStatusDiscoveryServiceClient::new(CsdsService::new());
    timeout(RPC_TIMEOUT, csds.fetch_client_status(request))
        .await
        .map_err(|_| format!("timed out fetching CSDS for {target}"))??
        .into_inner()
        .config
        .into_iter()
        .find(|c| c.client_scope == target)
        .ok_or_else(|| format!("CSDS has no client for {target}").into())
}
