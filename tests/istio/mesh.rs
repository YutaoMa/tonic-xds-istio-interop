use kube::api::{ApiResource, DynamicObject, GroupVersionKind, Patch, PatchParams};
use kube::{Api, Client, Config};
use serde_json::{Value, json};
use tokio::time::timeout;

use crate::{TestResult, greeter::RPC_TIMEOUT};

pub(super) fn istio_api(kind: &str) -> TestResult<Api<DynamicObject>> {
    let kube = Client::try_from(Config::incluster()?)?;
    let resource = ApiResource::from_gvk(&GroupVersionKind::gvk(
        "networking.istio.io",
        "v1beta1",
        kind,
    ));
    Ok(Api::default_namespaced_with(kube, &resource))
}

pub(super) async fn set_route_subset(
    routes: &Api<DynamicObject>,
    name: &str,
    subset: &str,
) -> TestResult<()> {
    replace_field(
        routes,
        name,
        "/spec/http/0/route/0/destination/subset",
        json!(subset),
    )
    .await
}

pub(super) async fn replace_field(
    api: &Api<DynamicObject>,
    name: &str,
    path: &str,
    value: Value,
) -> TestResult<()> {
    let patch = Patch::<()>::Json(serde_json::from_value(json!([{
        "op": "replace", "path": path, "value": value,
    }]))?);
    timeout(
        RPC_TIMEOUT,
        api.patch(name, &PatchParams::default(), &patch),
    )
    .await
    .map_err(|_| format!("timed out setting {name}{path} to {value}"))?
    .map_err(|err| format!("setting {name}{path} to {value}: {err}"))?;
    Ok(())
}
