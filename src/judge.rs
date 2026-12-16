use std::error::Error;
use std::fmt::Write;
use std::future::Future;

use rig::extractor::Extractor;
use rig::providers::openai::{CompletionModel, CompletionsClient};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::decision::Decision;
use crate::policy::Policy;
use crate::proto::TransactionRequest;

// The doc comments below become the field descriptions the model sees.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
pub struct Judgment {
    /// allow, review (a person should look first) or deny.
    pub decision: Decision,
    /// How likely the transaction is fraud or breaks a policy, from 0 to 100.
    pub risk_score: u8,
    /// Ids of the policies behind the decision. Empty when none apply.
    pub policy_ids: Vec<String>,
    /// One or two sentences a reviewer can act on.
    pub reasoning: String,
}

pub type JudgeError = Box<dyn Error + Send + Sync>;

pub trait Judge: Send + Sync + 'static {
    /// `flagged` holds the ids of the policies the rule checks already matched.
    fn judge(
        &self,
        tx: &TransactionRequest,
        flagged: &[&str],
    ) -> impl Future<Output = Result<Judgment, JudgeError>> + Send;
}

pub struct OpenAiJudge {
    extractor: Extractor<CompletionModel, Judgment>,
}

impl OpenAiJudge {
    /// `base_url` points at any OpenAI-compatible API, like Ollama's. `None` means OpenAI.
    pub fn new(
        api_key: &str,
        base_url: Option<&str>,
        model: &str,
        policies: &[Policy],
    ) -> Result<Self, JudgeError> {
        let mut builder = CompletionsClient::builder().api_key(api_key);
        if let Some(base_url) = base_url {
            builder = builder.base_url(base_url);
        }
        let extractor = builder
            .build()?
            .extractor::<Judgment>(model)
            .preamble(&preamble(policies))
            .retries(1)
            .build();
        Ok(Self { extractor })
    }
}

impl Judge for OpenAiJudge {
    async fn judge(
        &self,
        tx: &TransactionRequest,
        flagged: &[&str],
    ) -> Result<Judgment, JudgeError> {
        Ok(self.extractor.extract(describe(tx, flagged)).await?)
    }
}

fn preamble(policies: &[Policy]) -> String {
    let mut preamble = String::from(
        "You review card payments for a bank before they go through. Check each one \
         against the policies below and decide whether to allow it, send it to a person \
         for review, or deny it. Cite the ids of the policies you applied. Allow anything \
         no policy covers unless it looks like fraud.\n\nPolicies:\n",
    );
    for policy in policies {
        let _ = writeln!(
            preamble,
            "- {} ({:?}): {}",
            policy.id, policy.action, policy.text
        );
    }
    preamble
}

fn describe(tx: &TransactionRequest, flagged: &[&str]) -> String {
    let flagged = if flagged.is_empty() {
        "none".to_owned()
    } else {
        flagged.join(", ")
    };
    format!(
        "User: {}\nAmount: {} {}\nMerchant: {} (category: {})\nCountry: {}, home country: {}\n\
         Account age: {} days\nPolicies the rule checks matched: {flagged}",
        tx.user_id,
        major_units(tx.amount_minor, &tx.currency),
        tx.currency,
        tx.merchant,
        or_unknown(&tx.merchant_category),
        or_unknown(&tx.country),
        or_unknown(&tx.home_country),
        tx.account_age_days,
    )
}

fn or_unknown(value: &str) -> &str {
    if value.is_empty() { "unknown" } else { value }
}

/// Writes 120000 USD as 1200.00 so the model doesn't read cents as dollars.
/// Inspect has already rejected negative amounts.
fn major_units(minor: i64, currency: &str) -> String {
    let digits = match currency.to_ascii_uppercase().as_str() {
        "JPY" | "KRW" | "VND" | "CLP" | "ISK" | "UGX" | "XAF" | "XOF" => 0,
        "BHD" | "JOD" | "KWD" | "OMR" | "TND" => 3,
        _ => 2,
    };
    if digits == 0 {
        return minor.to_string();
    }
    let scale = 10_i64.pow(digits);
    format!(
        "{}.{:0width$}",
        minor / scale,
        minor % scale,
        width = digits as usize
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_model_answer() {
        let judgment: Judgment = serde_json::from_str(
            r#"{"decision":"review","risk_score":40,"policy_ids":[],"reasoning":"New account."}"#,
        )
        .unwrap();
        assert_eq!(judgment.decision, Decision::Review);
    }

    #[test]
    fn writes_amounts_in_major_units() {
        assert_eq!(major_units(120_000, "USD"), "1200.00");
        assert_eq!(major_units(5, "eur"), "0.05");
        assert_eq!(major_units(1_500, "JPY"), "1500");
        assert_eq!(major_units(1_234, "KWD"), "1.234");
    }
}
