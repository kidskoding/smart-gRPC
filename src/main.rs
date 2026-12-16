use std::time::Duration;

use dotenvy::dotenv;
use rig::client::ProviderClient;
use rig::providers::openai::{self, CompletionsClient};
use tonic::transport::Server;
use tonic_reflection::server::Builder;

use smart_grpc::judge::OpenAiJudge;
use smart_grpc::policy;
use smart_grpc::proto::{self, smart_sentinel_server::SmartSentinelServer};
use smart_grpc::sentinel::Sentinel;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    dotenv().ok();

    let policies = policy::load("policies.toml")?;
    let client = CompletionsClient::from_env();
    let judge = OpenAiJudge::new(&client, openai::GPT_4O, &policies);
    let sentinel = Sentinel::new(policies, Some(judge), Duration::from_secs(10));

    let addr = "[::1]:8000".parse()?;
    println!("gRPC server starting at [::1]:8000!");

    let reflection_service = Builder::configure()
        .register_encoded_file_descriptor_set(proto::FILE_DESCRIPTOR_SET)
        .build_v1()?;

    Server::builder()
        .add_service(reflection_service)
        .add_service(SmartSentinelServer::new(sentinel))
        .serve(addr)
        .await?;

    Ok(())
}
