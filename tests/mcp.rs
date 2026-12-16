use std::time::Duration;

use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, CallToolResult, ClientConfig};
use rmcp::service::{RoleClient, RunningService};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

use smart_grpc::decision::Decision;
use smart_grpc::judge::OpenAiJudge;
use smart_grpc::mcp::{Gateway, Source, Verdict};
use smart_grpc::policy;
use smart_grpc::sentinel::Sentinel;

struct Session {
    client: RunningService<RoleClient, ClientConfig>,
    _stop: Option<oneshot::Sender<()>>,
}

impl Session {
    async fn call(&self, payment: Value) -> CallToolResult {
        let Value::Object(arguments) = payment else {
            panic!("a payment is a JSON object");
        };
        self.client
            .call_tool(CallToolRequestParams::new("inspect_payment").with_arguments(arguments))
            .await
            .unwrap()
    }
}

async fn connect(url: &str, stop: Option<oneshot::Sender<()>>) -> Session {
    let (server_side, client_side) = tokio::io::duplex(64 * 1024);
    let gateway = Gateway::new(url).unwrap();
    tokio::spawn(async move {
        let server = gateway.serve(server_side).await.unwrap();
        server.waiting().await.unwrap();
    });
    let client = ClientConfig::default().serve(client_side).await.unwrap();
    Session {
        client,
        _stop: stop,
    }
}

async fn start() -> Session {
    let policies = policy::load(concat!(env!("CARGO_MANIFEST_DIR"), "/policies.toml")).unwrap();
    let sentinel = Sentinel::new(policies, None::<OpenAiJudge>, Duration::from_secs(5));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, stopped) = oneshot::channel();
    tokio::spawn(smart_grpc::server::serve(sentinel, listener, async {
        stopped.await.ok();
    }));
    connect(&format!("http://{addr}"), Some(stop)).await
}

fn groceries() -> Value {
    json!({
        "user_id": "u_42",
        "amount_minor": 4500,
        "currency": "USD",
        "merchant": "Corner Grocer",
        "merchant_category": "groceries",
        "account_age_days": 400,
    })
}

fn verdict(result: CallToolResult) -> Verdict {
    assert_ne!(result.is_error, Some(true), "{result:?}");
    serde_json::from_value(result.structured_content.unwrap()).unwrap()
}

fn error_text(result: CallToolResult) -> String {
    assert_eq!(result.is_error, Some(true), "{result:?}");
    result.content[0].as_text().unwrap().text.clone()
}

#[tokio::test]
async fn lists_the_tool() {
    let session = start().await;
    let tools = session.client.list_all_tools().await.unwrap();
    assert_eq!(tools.len(), 1);
    let tool = &tools[0];
    assert_eq!(tool.name, "inspect_payment");
    assert!(tool.output_schema.is_some());
    let required = &tool.input_schema["required"];
    assert!(
        required
            .as_array()
            .unwrap()
            .contains(&json!("amount_minor"))
    );
    assert!(!required.as_array().unwrap().contains(&json!("country")));
}

#[tokio::test]
async fn inspects_payments() {
    let session = start().await;

    let allowed = verdict(session.call(groceries()).await);
    assert_eq!(allowed.decision, Decision::Allow);
    assert_eq!(allowed.source, Source::Rules);
    assert_eq!(allowed.risk_score, None);

    let mut crypto = groceries();
    crypto["merchant_category"] = json!("crypto");
    let denied = verdict(session.call(crypto).await);
    assert_eq!(denied.decision, Decision::Deny);
    assert_eq!(denied.policy_ids, ["blocked-categories"]);
}

#[tokio::test]
async fn passes_on_a_bad_request() {
    let session = start().await;
    let mut payment = groceries();
    payment["currency"] = json!("dollars");
    let message = error_text(session.call(payment).await);
    assert!(message.contains("currency"), "{message}");
}

#[tokio::test]
async fn says_when_the_server_is_down() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);

    let session = connect(&url, None).await;
    let message = error_text(session.call(groceries()).await);
    assert!(message.contains("Couldn't reach smart-grpc"), "{message}");
}
