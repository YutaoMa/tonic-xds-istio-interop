use std::fs::{File, Permissions};
use std::future::Future;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use tempfile::TempDir;
use tokio::io::copy_bidirectional;
use tokio::net::{UnixListener, UnixStream};
use tokio::time::timeout;
use tonic_xds::BootstrapConfig;

use crate::TestResult;

pub(super) struct AdsRelay {
    listener: UnixListener,
    agent_socket: PathBuf,
    _dir: TempDir,
}

impl AdsRelay {
    pub(super) fn from_agent() -> TestResult<(Self, BootstrapConfig)> {
        let file = File::open(std::env::var("GRPC_XDS_BOOTSTRAP")?)?;
        let mut bootstrap: Value = serde_json::from_reader(file)?;
        let servers = bootstrap
            .get_mut("xds_servers")
            .and_then(Value::as_array_mut)
            .ok_or("missing xds_servers in the agent bootstrap")?;
        let [server] = servers.as_mut_slice() else {
            return Err("expected exactly one ADS server in the agent bootstrap".into());
        };
        let Some(Value::String(uri)) = server.get_mut("server_uri") else {
            return Err("missing server_uri in the agent bootstrap".into());
        };
        let agent_socket = uri
            .strip_prefix("unix://")
            .map(Path::new)
            .filter(|path| path.is_absolute())
            .ok_or("expected an absolute grpc-agent Unix socket")?
            .to_owned();

        let dir = tempfile::Builder::new()
            .permissions(Permissions::from_mode(0o700))
            .tempdir()?;
        let socket = dir.path().join("ads.sock");
        let listener = UnixListener::bind(&socket)?;
        *uri = format!("unix://{}", socket.display());
        let relay = Self {
            listener,
            agent_socket,
            _dir: dir,
        };
        Ok((relay, serde_json::from_value(bootstrap)?))
    }

    // Both streams are dropped before returning. No connection is forwarded
    // between calls, even if the client's reconnect is already in the accept queue.
    pub(super) async fn forward_until(
        &self,
        phase: &str,
        observation: impl Future<Output = TestResult<()>>,
    ) -> TestResult<()> {
        timeout(Duration::from_secs(35), async {
            let (mut client, _) = self.listener.accept().await?;
            let mut agent = UnixStream::connect(&self.agent_socket).await?;
            tokio::select! {
                result = copy_bidirectional(&mut client, &mut agent) => {
                    result?;
                    Err(format!("ADS connection closed during {phase}").into())
                }
                result = observation => result,
            }
        })
        .await
        .map_err(|_| format!("timed out waiting for the {phase} ADS connection and route"))?
    }
}
