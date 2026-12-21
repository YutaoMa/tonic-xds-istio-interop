//! Minimal helloworld greeter server for the interop harness.
//!
//! Listens on `PORT` (default 50051), serves the `Greeter.SayHello` RPC. The
//! response embeds `SERVER_NAME` (default the pod hostname) so the client can
//! observe load-balancing across replicas.

mod held_calls;

use std::collections::HashMap;
use std::env;
use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::Duration;

use tonic::transport::Server;
use tonic::{Request, Response, Status};
use tonic_xds::testutil::proto::helloworld::greeter_server::{Greeter, GreeterServer};
use tonic_xds::testutil::proto::helloworld::{HelloReply, HelloRequest};

#[derive(Default)]
struct GreeterImpl {
    server_name: String,
    attempts: Mutex<HashMap<String, u32>>,
    held_calls: held_calls::HeldCalls,
}

#[tonic::async_trait]
impl Greeter for GreeterImpl {
    async fn say_hello(
        &self,
        request: Request<HelloRequest>,
    ) -> Result<Response<HelloReply>, Status> {
        if let Some(action) = request.metadata().get("x-greeter-gate") {
            tokio::time::timeout(
                Duration::from_secs(30),
                self.held_calls
                    .probe(&request.get_ref().name, action.as_bytes()),
            )
            .await
            .map_err(|_| Status::deadline_exceeded("greeter gate timed out"))??;
        }
        if let Some(delay) = request.metadata().get("x-greeter-delay-ms") {
            let millis = delay
                .to_str()
                .ok()
                .and_then(|s| s.parse::<u16>().ok())
                .ok_or_else(|| Status::invalid_argument("x-greeter-delay-ms must be 0..=65535"))?;
            tokio::time::sleep(Duration::from_millis(millis.into())).await;
        }
        if let Some(probe) = request.metadata().get("x-greeter-probe") {
            let id = &request.get_ref().name;
            let mut attempts = self
                .attempts
                .lock()
                .map_err(|_| Status::internal("greeter attempt counter poisoned"))?;
            match probe.as_bytes() {
                b"fail-once" => {
                    let count = attempts.entry(id.clone()).or_default();
                    *count += 1;
                    if *count == 1 {
                        return Err(Status::unavailable("first greeter attempt"));
                    }
                }
                b"take-attempts" => {
                    let count = attempts.remove(id).ok_or_else(|| {
                        Status::not_found(format!("no greeter attempts for {id}"))
                    })?;
                    return Ok(Response::new(HelloReply {
                        message: count.to_string(),
                    }));
                }
                _ => return Err(Status::invalid_argument("unknown greeter probe")),
            }
        }
        let name = request.into_inner().name;
        let reply = HelloReply {
            message: format!("{}: Hello, {}", self.server_name, name),
        };
        Ok(Response::new(reply))
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port: u16 = env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(50051);
    let addr: SocketAddr = format!("0.0.0.0:{port}").parse()?;

    let server_name = env::var("SERVER_NAME")
        .or_else(|_| env::var("HOSTNAME"))
        .unwrap_or_else(|_| "greeter".into());

    println!("greeter '{server_name}' listening on {addr}");

    Server::builder()
        .add_service(GreeterServer::new(GreeterImpl {
            server_name,
            ..Default::default()
        }))
        .serve(addr)
        .await?;

    Ok(())
}
