use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use smart_grpc::decision::Decision;
use smart_grpc::judge::{Judge, OpenAiJudge};
use smart_grpc::policy;
use smart_grpc::proto::TransactionRequest;

fn tool_call(arguments: Value) -> Value {
    json!({
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "created": 0,
        "model": "gpt-4o-mini",
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": { "name": "submit", "arguments": arguments.to_string() }
                }]
            },
            "finish_reason": "tool_calls"
        }],
        "usage": { "prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2 }
    })
}

#[tokio::test]
async fn asks_an_openai_compatible_api() {
    let api = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(tool_call(json!({
            "decision": "deny",
            "risk_score": 91,
            "policy_ids": ["disguised-merchant"],
            "reasoning": "LuckyStake is an online casino listed as retail."
        }))))
        .expect(1)
        .mount(&api)
        .await;

    let policies = policy::load(concat!(env!("CARGO_MANIFEST_DIR"), "/policies.toml")).unwrap();
    let judge = OpenAiJudge::new("test-key", Some(&api.uri()), "gpt-4o-mini", &policies).unwrap();
    let tx = TransactionRequest {
        user_id: "u_7".into(),
        amount_minor: 25_000,
        currency: "USD".into(),
        merchant: "LuckyStake".into(),
        merchant_category: "retail".into(),
        country: "US".into(),
        home_country: "US".into(),
        account_age_days: 90,
    };

    let judgment = judge.judge(&tx, &[]).await.unwrap();
    assert_eq!(judgment.decision, Decision::Deny);
    assert_eq!(judgment.risk_score, 91);
    assert_eq!(judgment.policy_ids, ["disguised-merchant"]);

    let request: Value = api.received_requests().await.unwrap()[0]
        .body_json()
        .unwrap();
    let sent = request.to_string();
    assert_eq!(request["model"], "gpt-4o-mini");
    assert!(
        sent.contains("disguised-merchant"),
        "policies go in the prompt"
    );
    assert!(sent.contains("250.00 USD"), "amounts go in major units");
    assert!(
        sent.contains("\"submit\""),
        "the answer comes back as a tool call"
    );
}
