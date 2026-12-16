use std::time::Duration;

use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tonic::Code;
use tonic::transport::Channel;
use tonic_health::pb::HealthCheckRequest;
use tonic_health::pb::health_check_response::ServingStatus;
use tonic_health::pb::health_client::HealthClient;

use smart_grpc::decision::Decision;
use smart_grpc::judge::{Judge, JudgeError, Judgment};
use smart_grpc::policy;
use smart_grpc::proto::smart_sentinel_client::SmartSentinelClient;
use smart_grpc::proto::{self, Source, TransactionRequest};
use smart_grpc::sentinel::Sentinel;

struct Allows;

impl Judge for Allows {
    async fn judge(&self, _: &TransactionRequest, _: &[&str]) -> Result<Judgment, JudgeError> {
        Ok(Judgment {
            decision: Decision::Allow,
            risk_score: 8,
            policy_ids: Vec::new(),
            reasoning: "Ordinary grocery run.".into(),
        })
    }
}

struct Server {
    channel: Channel,
    _stop: oneshot::Sender<()>,
}

async fn start() -> Server {
    let policies = policy::load(concat!(env!("CARGO_MANIFEST_DIR"), "/policies.toml")).unwrap();
    let sentinel = Sentinel::new(policies, Some(Allows), Duration::from_secs(5));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, stopped) = oneshot::channel();
    tokio::spawn(smart_grpc::server::serve(sentinel, listener, async {
        stopped.await.ok();
    }));
    let channel = Channel::from_shared(format!("http://{addr}"))
        .unwrap()
        .connect()
        .await
        .unwrap();
    Server {
        channel,
        _stop: stop,
    }
}

fn groceries() -> TransactionRequest {
    TransactionRequest {
        user_id: "u_42".into(),
        amount_minor: 4_500,
        currency: "USD".into(),
        merchant: "Corner Grocer".into(),
        merchant_category: "groceries".into(),
        country: "US".into(),
        home_country: "US".into(),
        account_age_days: 400,
    }
}

#[tokio::test]
async fn inspects_payments_over_grpc() {
    let server = start().await;
    let mut client = SmartSentinelClient::new(server.channel.clone());

    let allowed = client.inspect(groceries()).await.unwrap().into_inner();
    assert_eq!(allowed.decision(), proto::Decision::Allow);
    assert_eq!(allowed.source(), Source::Model);
    assert_eq!(allowed.risk_score, Some(8));

    let crypto = TransactionRequest {
        merchant_category: "crypto".into(),
        ..groceries()
    };
    let denied = client.inspect(crypto).await.unwrap().into_inner();
    assert_eq!(denied.decision(), proto::Decision::Deny);
    assert_eq!(denied.source(), Source::Rules);
    assert_eq!(denied.policy_ids, ["blocked-categories"]);
}

#[tokio::test]
async fn rejects_a_bad_request() {
    let server = start().await;
    let mut client = SmartSentinelClient::new(server.channel.clone());
    let request = TransactionRequest {
        currency: "dollars".into(),
        ..groceries()
    };
    let status = client.inspect(request).await.unwrap_err();
    assert_eq!(status.code(), Code::InvalidArgument);
}

#[tokio::test]
async fn reports_healthy() {
    let server = start().await;
    let response = HealthClient::new(server.channel.clone())
        .check(HealthCheckRequest {
            service: "sentinel.v1.SmartSentinel".into(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(response.status(), ServingStatus::Serving);
}
