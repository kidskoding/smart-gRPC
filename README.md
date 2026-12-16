# smart-grpc

A gRPC service that checks a payment against your policies before it goes through, and answers allow, review or deny.

Plain rules handle the clear cases, like a $2,500 charge on a 12-day-old account. An LLM reads the rest against the same policies and catches what rules miss, like a casino listed as "entertainment". The model can make a decision stricter than the rules but never looser, so a bad answer or a prompt injection in a merchant name can't let through a payment the rules denied. If the model fails or takes too long, the payment goes to review.

It also ships an MCP server, so an AI agent can check a payment before it makes one.

## How it works

```mermaid
flowchart LR
    client[Client or agent] -->|Inspect| rules[Rule checks<br>policies.toml]
    rules -->|deny| verdict[Verdict]
    rules -->|allow or review| model[LLM]
    model -->|"same or stricter"| verdict
    model -.->|error or timeout| review[Review]
    review --> verdict
```

1. Every policy with a `when` table is checked in code. The strictest match sets a floor.
2. A deny from the rules is final, and the model isn't asked.
3. Otherwise the model sees the payment, every policy and which ones already matched. It returns a decision, a risk score from 0 to 100, the policy ids it applied and a short reason.
4. The verdict is the stricter of the floor and the model's decision, and it says what decided: the rules, the model or a fallback.

Without a model configured, the rules decide alone.

## Quickstart

You need Rust nightly and `protoc`. [devenv](https://devenv.sh) sets up both, plus grpcurl:

```sh
git clone https://github.com/kidskoding/smart-grpc
cd smart-grpc
devenv shell
cargo run
```

The server listens on `127.0.0.1:50051` with reflection on, so grpcurl needs no proto file:

```sh
grpcurl -plaintext -d '{
  "user_id": "u_42",
  "amount_minor": 250000,
  "currency": "USD",
  "merchant": "Northwind Electronics",
  "merchant_category": "electronics",
  "country": "US",
  "home_country": "US",
  "account_age_days": 12
}' localhost:50051 sentinel.v1.SmartSentinel/Inspect
```

```json
{
  "decision": "DECISION_DENY",
  "policyIds": [
    "new-account-limit"
  ],
  "reasoning": "Deny payments over $1,000 from accounts younger than 30 days.",
  "source": "SOURCE_RULES"
}
```

A request with a missing `user_id`, a negative amount or a currency that isn't a three-letter code gets `INVALID_ARGUMENT`. The standard health service answers on `grpc.health.v1.Health/Check`.

## Adding a model

smart-grpc talks to any API that speaks OpenAI's Chat Completions, and the model needs tool calling. With OpenAI:

```sh
OPENAI_API_KEY=sk-... cargo run
```

With a local model in [Ollama](https://ollama.com), no key needed:

```sh
OPENAI_BASE_URL=http://localhost:11434/v1 SMART_GRPC_MODEL=qwen2.5 cargo run
```

Settings can also go in a `.env` file, which git ignores.

| Flag | Environment variable | Default |
|------|----------------------|---------|
| `--addr` | `SMART_GRPC_ADDR` | `127.0.0.1:50051` |
| `--policies` | `SMART_GRPC_POLICIES` | `policies.toml` |
| `--model` | `SMART_GRPC_MODEL` | `gpt-4o-mini` |
| `--base-url` | `OPENAI_BASE_URL` | OpenAI |
| `--api-key` | `OPENAI_API_KEY` | none, so the rules decide alone |
| `--timeout` | `SMART_GRPC_TIMEOUT` | `10` seconds before the payment goes to review |

The server logs one line per payment with the decision, what decided and how long it took. `RUST_LOG` changes the level.

## Policies

Policies live in [`policies.toml`](policies.toml). Each one has an id, the text the model reads and an action, `review` or `deny`:

```toml
[[policy]]
id = "new-account-limit"
text = "Deny payments over $1,000 from accounts younger than 30 days."
action = "deny"
when = { currency = "USD", amount_over = 100000, account_younger_than_days = 30 }

[[policy]]
id = "disguised-merchant"
text = "Deny payments to merchants that look like gambling or crypto but are listed under another category."
action = "deny"
```

A policy with a `when` table is checked in code. A policy without one is left to the model. Every field set in `when` has to hold for it to match:

| Field | Matches when |
|-------|--------------|
| `currency` | the payment is in this currency |
| `amount_over` | the amount is above this, in the currency's smallest unit, so it needs `currency` too |
| `account_younger_than_days` | the account is younger than this |
| `merchant_category_in` | the merchant category is one of these |
| `abroad` | the payment country differs from the home country (`true`) or matches it (`false`) |

The server checks the file when it starts and refuses to run on a duplicate id, an `allow` action or an empty `when`.

## API

The service is defined in [`proto/sentinel.proto`](proto/sentinel.proto). Amounts are whole numbers in the currency's smallest unit, so 1999 in USD is $19.99, and the model sees them as 19.99 USD.

A `Verdict` has the `decision`, a `risk_score` when the model answered, the `policy_ids` behind the decision, the `reasoning` and the `source`:

- `SOURCE_RULES`: the rule checks decided, either alone or because the model's answer was looser.
- `SOURCE_MODEL`: the model decided.
- `SOURCE_FALLBACK`: the model failed or timed out, so the payment went to review.

## MCP

`smart-grpc-mcp` is an MCP server over stdio with one tool, `inspect_payment`. It sends the payment to a running smart-grpc server and returns the verdict as structured output. The tool tells the agent to pay only on allow, hold the payment for a person on review and stop on deny.

Install both binaries and add the MCP server to Claude Code:

```sh
cargo install --path .
claude mcp add smart-grpc -- smart-grpc-mcp
```

For other clients, the config is usually:

```json
{
  "mcpServers": {
    "smart-grpc": {
      "command": "smart-grpc-mcp",
      "env": { "SMART_GRPC_URL": "http://127.0.0.1:50051" }
    }
  }
}
```

`SMART_GRPC_URL` (or `--server`) defaults to `http://127.0.0.1:50051`. If smart-grpc isn't running, the tool says so instead of guessing.

## Development

```sh
devenv shell
cargo fmt
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

The tests don't need a model or a key. They cover the rules, how the model's answer and failures combine with them, the gRPC server, the OpenAI client against a mock server and the MCP tool. CI runs the same commands inside the devenv shell.

## License

[MIT](LICENSE)
