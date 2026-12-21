use std::collections::{HashMap, hash_map::Entry};
use tokio::sync::{oneshot, watch};
use tonic::Status;

#[derive(Default)]
pub(super) struct HeldCalls {
    releases: watch::Sender<HashMap<String, oneshot::Sender<()>>>,
}

impl HeldCalls {
    pub(super) async fn probe(&self, id: &str, action: &[u8]) -> Result<(), Status> {
        match action {
            b"hold" => {
                let (release, wait) = oneshot::channel();
                let registered = self.releases.send_if_modified(|calls| {
                    // Discard registrations left by cancelled or timed-out RPCs.
                    calls.retain(|_, release| !release.is_closed());
                    if let Entry::Vacant(slot) = calls.entry(id.to_owned()) {
                        slot.insert(release);
                        true
                    } else {
                        false
                    }
                });
                if !registered {
                    return Err(Status::already_exists(format!("already holding {id}")));
                }
                wait.await
                    .map_err(|_| Status::aborted(format!("lost release for {id}")))
            }
            b"wait-held" => {
                self.releases
                    .subscribe()
                    .wait_for(|calls| calls.get(id).is_some_and(|release| !release.is_closed()))
                    .await
                    .map_err(|_| Status::aborted("greeter gate closed"))?;
                Ok(())
            }
            b"release" => {
                let mut release = None;
                self.releases
                    .send_modify(|calls| release = calls.remove(id));
                release
                    .ok_or_else(|| Status::not_found(format!("no held call for {id}")))?
                    .send(())
                    .map_err(|_| Status::failed_precondition(format!("call {id} already ended")))
            }
            _ => Err(Status::invalid_argument("unknown greeter gate action")),
        }
    }
}
