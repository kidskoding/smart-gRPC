use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tonic::codegen::http::uri::InvalidUri;
use tonic::transport::Channel;
use tonic::{Code, Status};

use crate::decision::Decision;
use crate::proto::smart_sentinel_client::SmartSentinelClient;
use crate::proto::{self, TransactionRequest};

/// A payment an agent is about to make.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct Payment {
    /// Who is paying.
    pub user_id: String,
    /// Amount in the currency's smallest unit: 2500 is $25.00 in USD and ¥2500 in JPY.
    pub amount_minor: i64,
    /// ISO 4217 code, like USD.
    pub currency: String,
    /// Who gets paid.
    pub merchant: String,
    /// Merchant category, like groceries or travel.
    #[serde(default)]
    pub merchant_category: Option<String>,
    /// ISO 3166 code of the country the payment is made in.
    #[serde(default)]
    pub country: Option<String>,
    /// ISO 3166 code of the payer's home country.
    #[serde(default)]
    pub home_country: Option<String>,
    /// Days since the payer's account was opened.
    pub account_age_days: u32,
}

impl From<Payment> for TransactionRequest {
    fn from(payment: Payment) -> Self {
        Self {
            user_id: payment.user_id,
            amount_minor: payment.amount_minor,
            currency: payment.currency,
            merchant: payment.merchant,
            merchant_category: payment.merchant_category.unwrap_or_default(),
            country: payment.country.unwrap_or_default(),
            home_country: payment.home_country.unwrap_or_default(),
            account_age_days: payment.account_age_days,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Rules,
    Model,
    Fallback,
}

/// What smart-grpc decided about a payment.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct Verdict {
    /// allow: go ahead. review: hold it for a person. deny: don't pay.
    pub decision: Decision,
    /// How risky the model judged the payment, from 0 to 100. Missing when the rules decided alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk_score: Option<u32>,
    /// Policies the payment broke or came close to.
    pub policy_ids: Vec<String>,
    pub reasoning: String,
    /// What decided: the rules, the model, or a fallback when the model failed.
    pub source: Source,
}

impl TryFrom<proto::Verdict> for Verdict {
    type Error = String;

    fn try_from(verdict: proto::Verdict) -> Result<Self, String> {
        let decision = match verdict.decision() {
            proto::Decision::Allow => Decision::Allow,
            proto::Decision::Review => Decision::Review,
            proto::Decision::Deny => Decision::Deny,
            proto::Decision::Unspecified => return Err("smart-grpc sent no decision".into()),
        };
        let source = match verdict.source() {
            proto::Source::Rules => Source::Rules,
            proto::Source::Model => Source::Model,
            proto::Source::Fallback => Source::Fallback,
            proto::Source::Unspecified => return Err("smart-grpc sent no source".into()),
        };
        Ok(Self {
            decision,
            risk_score: verdict.risk_score,
            policy_ids: verdict.policy_ids,
            reasoning: verdict.reasoning,
            source,
        })
    }
}

/// An MCP server that hands payments to a running smart-grpc server.
#[derive(Clone)]
pub struct Gateway {
    client: SmartSentinelClient<Channel>,
    url: String,
    tool_router: ToolRouter<Self>,
}

impl Gateway {
    /// Connects on the first call, so the MCP server can start before smart-grpc does.
    pub fn new(url: &str) -> Result<Self, InvalidUri> {
        let channel = Channel::from_shared(url.to_owned())?.connect_lazy();
        Ok(Self {
            client: SmartSentinelClient::new(channel),
            url: url.to_owned(),
            tool_router: Self::tool_router(),
        })
    }

    fn explain(&self, status: Status) -> String {
        match status.code() {
            Code::InvalidArgument => status.message().to_owned(),
            Code::Unavailable => {
                format!("Couldn't reach smart-grpc at {}. Is it running?", self.url)
            }
            _ => format!("smart-grpc failed: {}", status.message()),
        }
    }
}

#[tool_router]
impl Gateway {
    #[tool(
        description = "Check a payment against the payment policies before you make it. \
            Pay only when the decision is allow. On review, hold the payment and ask a person. \
            On deny, don't pay, and tell the user the reasoning.",
        annotations(read_only_hint = true)
    )]
    async fn inspect_payment(
        &self,
        Parameters(payment): Parameters<Payment>,
    ) -> Result<Json<Verdict>, String> {
        let verdict = self
            .client
            .clone()
            .inspect(TransactionRequest::from(payment))
            .await
            .map_err(|status| self.explain(status))?;
        Verdict::try_from(verdict.into_inner()).map(Json)
    }
}

#[tool_handler(
    router = self.tool_router,
    name = "smart-grpc",
    instructions = "Call inspect_payment before every payment and follow its decision."
)]
impl ServerHandler for Gateway {}
