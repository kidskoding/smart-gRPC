use std::error::Error;
use std::future::Future;

use tokio::net::TcpListener;
use tonic::transport::Server;
use tonic::transport::server::TcpIncoming;

use crate::judge::Judge;
use crate::proto::FILE_DESCRIPTOR_SET;
use crate::proto::smart_sentinel_server::SmartSentinelServer;
use crate::sentinel::Sentinel;

/// Serves Inspect alongside gRPC health checks and reflection until `shutdown` resolves.
pub async fn serve<J: Judge>(
    sentinel: Sentinel<J>,
    listener: TcpListener,
    shutdown: impl Future<Output = ()> + Send,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let reflection = tonic_reflection::server::Builder::configure()
        .register_encoded_file_descriptor_set(FILE_DESCRIPTOR_SET)
        .register_encoded_file_descriptor_set(tonic_health::pb::FILE_DESCRIPTOR_SET)
        .build_v1()?;
    let (health_reporter, health) = tonic_health::server::health_reporter();
    health_reporter
        .set_serving::<SmartSentinelServer<Sentinel<J>>>()
        .await;

    Server::builder()
        .add_service(health)
        .add_service(reflection)
        .add_service(SmartSentinelServer::new(sentinel))
        .serve_with_incoming_shutdown(TcpIncoming::from(listener), shutdown)
        .await?;
    Ok(())
}
