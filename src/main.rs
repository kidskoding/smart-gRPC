use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use clap::Parser;
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

use smart_grpc::judge::OpenAiJudge;
use smart_grpc::policy;
use smart_grpc::sentinel::Sentinel;

/// Checks payments against your policies with rules first and an LLM second, over gRPC.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Address to listen on.
    #[arg(long, env = "SMART_GRPC_ADDR", default_value = "127.0.0.1:50051")]
    addr: SocketAddr,

    /// Policies file.
    #[arg(long, env = "SMART_GRPC_POLICIES", default_value = "policies.toml")]
    policies: PathBuf,

    /// Model to ask after the rule checks.
    #[arg(long, env = "SMART_GRPC_MODEL", default_value = "gpt-4o-mini")]
    model: String,

    /// Any OpenAI-compatible API, like http://localhost:11434/v1 for Ollama.
    #[arg(long, env = "OPENAI_BASE_URL")]
    base_url: Option<String>,

    /// API key for the model. Without a key or a base URL, the rules decide alone.
    #[arg(long, env = "OPENAI_API_KEY", hide_env_values = true)]
    api_key: Option<String>,

    /// Seconds to wait for the model before sending the payment to review.
    #[arg(long, env = "SMART_GRPC_TIMEOUT", default_value_t = 10)]
    timeout: u64,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    let args = Args::parse();

    let policies = policy::load(&args.policies)?;
    let judge = if args.api_key.is_some() || args.base_url.is_some() {
        let api_key = args.api_key.as_deref().unwrap_or_default();
        let judge = OpenAiJudge::new(api_key, args.base_url.as_deref(), &args.model, &policies)?;
        tracing::info!(model = args.model, "asking the model after the rule checks");
        Some(judge)
    } else {
        tracing::info!("no OPENAI_API_KEY or OPENAI_BASE_URL, so the rules decide alone");
        None
    };
    tracing::info!(count = policies.len(), file = %args.policies.display(), "loaded policies");
    let sentinel = Sentinel::new(policies, judge, Duration::from_secs(args.timeout));

    let listener = TcpListener::bind(args.addr).await?;
    tracing::info!(addr = %listener.local_addr()?, "listening");
    smart_grpc::server::serve(sentinel, listener, async {
        tokio::signal::ctrl_c().await.ok();
        tracing::info!("shutting down");
    })
    .await
}
