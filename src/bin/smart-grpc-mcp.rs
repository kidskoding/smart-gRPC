use std::io::{IsTerminal, stderr};

use clap::Parser;
use rmcp::ServiceExt;
use rmcp::transport::stdio;
use tracing_subscriber::EnvFilter;

use smart_grpc::mcp::Gateway;

/// Lets MCP clients like Claude Code check payments with a running smart-grpc server.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// The smart-grpc server to ask.
    #[arg(long, env = "SMART_GRPC_URL", default_value = "http://127.0.0.1:50051")]
    server: String,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // Stdout carries the MCP messages, so logs go to stderr.
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_writer(stderr)
        .with_ansi(stderr().is_terminal())
        .init();
    let args = Args::parse();

    let gateway = Gateway::new(&args.server)?;
    tracing::info!(server = args.server, "serving MCP over stdio");
    gateway.serve(stdio()).await?.waiting().await?;
    Ok(())
}
