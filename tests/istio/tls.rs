use std::{error::Error, fs, io, sync::Arc};

use envoy_types::pb::envoy::admin::v3::ClientResourceStatus;
use rustls::CertificateError;
use serde_json::{Value, json};
use tokio::{sync::Notify, time::timeout};
use tonic::transport::{Certificate, ClientTlsConfig, Endpoint};
use tonic_xds::{
    Instrument, KeyValue, MetricsRecorder, XdsChannelBuilder, XdsChannelConfig, XdsUri,
};

use crate::{
    TestResult, csds,
    greeter::{RPC_TIMEOUT, wait_for_endpoints},
};

const KUBE_CA: &str = "/var/run/secrets/kubernetes.io/serviceaccount/ca.crt";
const UNTRUSTED_SCOPE: &str = "direct-ads-untrusted";

#[tokio::test]
#[ignore = "requires direct TLS to istiod and the injected workload credentials in Kind"]
async fn direct_ads_validates_ca() -> TestResult<()> {
    let target = XdsUri::parse(&std::env::var("XDS_TARGET")?)?;
    let file = fs::File::open(std::env::var("GRPC_XDS_BOOTSTRAP")?)?;
    let bootstrap: Value = serde_json::from_reader(file)?;
    let address = bootstrap
        .pointer("/node/metadata/PROXY_CONFIG/discoveryAddress")
        .and_then(Value::as_str)
        .ok_or("agent bootstrap has no istiod discovery address")?;
    let uri = format!("https://{address}");
    let mut creds = bootstrap
        .pointer("/certificate_providers/default/config")
        .cloned()
        .ok_or("agent bootstrap has no workload certificate provider")?;
    let direct = |creds: &Value| -> TestResult<XdsChannelBuilder> {
        let mut bootstrap = bootstrap.clone();
        // Keep the injected node identity; do not offer the agent socket as a fallback.
        bootstrap["xds_servers"] = json!([{
            "server_uri": uri,
            "channel_creds": [{"type": "tls", "config": creds}],
        }]);
        let bootstrap = serde_json::from_value(bootstrap)?;
        Ok(XdsChannelBuilder::new(
            XdsChannelConfig::new(target.clone()).with_bootstrap(bootstrap),
        ))
    };

    let trusted = direct(&creds)?.build_grpc_channel()?;
    wait_for_endpoints(
        &mut trusted.xds_config(),
        "greeter EDS via direct ADS",
        |eps| !eps.is_empty(),
    )
    .await?;

    // The ADS worker reports connection failures without their TLS cause. Check
    // that this valid but unrelated CA actually produces UnknownIssuer at istiod.
    assert_unknown_issuer(&uri).await?;
    creds["ca_certificate_file"] = json!(KUBE_CA);
    let failure = Arc::new(AdsFailure::default());
    let untrusted = direct(&creds)?
        .with_xds_client_key(UNTRUSTED_SCOPE)
        .with_metrics_recorder(failure.clone())
        .build_grpc_channel()?;
    let mut snapshots = untrusted.xds_config();
    tokio::select! {
        snapshot = snapshots.next() => {
            snapshot.ok_or("untrusted ADS config watch closed")??;
            return Err("untrusted ADS client received a route configuration".into());
        }
        result = timeout(RPC_TIMEOUT, failure.0.notified()) => {
            result.map_err(|_| "untrusted ADS client never reported a server failure")?;
        }
    }
    let config = csds::client_config(UNTRUSTED_SCOPE, Default::default()).await?;
    let listener = config
        .generic_xds_configs
        .iter()
        .find(|r| r.type_url == "type.googleapis.com/envoy.config.listener.v3.Listener")
        .ok_or("untrusted ADS client did not request a listener")?;
    assert_eq!(listener.client_status(), ClientResourceStatus::Requested);
    assert!(
        config
            .generic_xds_configs
            .iter()
            .all(|r| r.version_info.is_empty() && r.xds_config.is_none()),
        "untrusted ADS client received resource contents or a version"
    );
    Ok(())
}

async fn assert_unknown_issuer(uri: &str) -> TestResult<()> {
    let tls = ClientTlsConfig::new().ca_certificate(Certificate::from_pem(fs::read(KUBE_CA)?));
    let endpoint = Endpoint::from_shared(uri.to_owned())?.tls_config(tls)?;
    let err = timeout(RPC_TIMEOUT, endpoint.connect())
        .await?
        .expect_err("istiod was trusted by the Kubernetes API CA");
    let mut cause: Option<&(dyn Error + 'static)> = Some(&err);
    while let Some(e) = cause {
        let tls = e.downcast_ref::<rustls::Error>().or_else(|| {
            e.downcast_ref::<io::Error>()?
                .get_ref()?
                .downcast_ref::<rustls::Error>()
        });
        if matches!(
            tls,
            Some(rustls::Error::InvalidCertificate(
                CertificateError::UnknownIssuer
            ))
        ) {
            return Ok(());
        }
        cause = e.source();
    }
    Err(format!("expected an unknown istiod issuer, got {err:?}").into())
}

#[derive(Default)]
struct AdsFailure(Notify);

impl MetricsRecorder for AdsFailure {
    fn add_counter_u64(&self, instrument: &'static Instrument, value: u64, _: &[KeyValue]) {
        if instrument.name == "grpc.xds_client.server_failure" && value > 0 {
            self.0.notify_one();
        }
    }

    fn add_up_down_counter_i64(&self, _: &'static Instrument, _: i64, _: &[KeyValue]) {}
    fn record_histogram_f64(&self, _: &'static Instrument, _: f64, _: &[KeyValue]) {}
    fn record_gauge_i64(&self, _: &'static Instrument, _: i64, _: &[KeyValue]) {}
}
