use std::error::Error;
use std::future::Future;

use rig::extractor::Extractor;
use rig::providers::openai::{CompletionModel, CompletionsClient};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::proto::TransactionRequest;

const PREAMBLE: &str = "\
You review card transactions for a bank before they go through. Check each one \
against the policies below and decide whether to allow it, send it to a person \
for review, or deny it. Cite the ids of the policies you applied. Allow anything \
no policy covers unless it looks like fraud.

Policies:
- new-account-limit: Deny transactions over $1,000 from accounts younger than 30 days.
- blocked-categories: Deny gambling and crypto merchants.
- unusual-location: Send transactions from unusual locations to review.";

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Allow,
    Review,
    Deny,
}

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
    fn judge(
        &self,
        tx: &TransactionRequest,
    ) -> impl Future<Output = Result<Judgment, JudgeError>> + Send;
}

pub struct OpenAiJudge {
    extractor: Extractor<CompletionModel, Judgment>,
}

impl OpenAiJudge {
    pub fn new(client: &CompletionsClient, model: &str) -> Self {
        let extractor = client
            .extractor::<Judgment>(model)
            .preamble(PREAMBLE)
            .retries(1)
            .build();
        Self { extractor }
    }
}

impl Judge for OpenAiJudge {
    async fn judge(&self, tx: &TransactionRequest) -> Result<Judgment, JudgeError> {
        let prompt = format!(
            "User {} wants to pay {} {} to {}. Location: {}. Account age: {} days.",
            tx.user_id, tx.amount, tx.currency, tx.merchant, tx.location, tx.user_account_age
        );
        Ok(self.extractor.extract(prompt).await?)
    }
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
}
