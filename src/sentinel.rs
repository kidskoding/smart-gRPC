use std::time::Duration;

use tonic::{Request, Response, Status};

use crate::judge::{self, Judge};
use crate::proto::smart_sentinel_server::SmartSentinel;
use crate::proto::{Decision, Source, TransactionRequest, Verdict};

pub struct Sentinel<J> {
    judge: J,
    timeout: Duration,
}

impl<J: Judge> Sentinel<J> {
    pub fn new(judge: J, timeout: Duration) -> Self {
        Self { judge, timeout }
    }

    pub async fn verdict(&self, tx: &TransactionRequest) -> Verdict {
        match tokio::time::timeout(self.timeout, self.judge.judge(tx)).await {
            Ok(Ok(judgment)) => Verdict {
                decision: Decision::from(judgment.decision).into(),
                risk_score: Some(judgment.risk_score.min(100).into()),
                policy_ids: judgment.policy_ids,
                reasoning: judgment.reasoning,
                source: Source::Model.into(),
            },
            Ok(Err(err)) => {
                tracing::warn!(user_id = tx.user_id, %err, "model failed");
                fallback("The model couldn't judge this transaction.")
            }
            Err(_) => {
                tracing::warn!(user_id = tx.user_id, "model timed out");
                fallback("The model didn't answer in time.")
            }
        }
    }
}

fn fallback(reasoning: &str) -> Verdict {
    Verdict {
        decision: Decision::Review.into(),
        risk_score: None,
        policy_ids: Vec::new(),
        reasoning: format!("{reasoning} Sent to review."),
        source: Source::Fallback.into(),
    }
}

impl From<judge::Decision> for Decision {
    fn from(decision: judge::Decision) -> Self {
        match decision {
            judge::Decision::Allow => Self::Allow,
            judge::Decision::Review => Self::Review,
            judge::Decision::Deny => Self::Deny,
        }
    }
}

#[tonic::async_trait]
impl<J: Judge> SmartSentinel for Sentinel<J> {
    async fn inspect(
        &self,
        request: Request<TransactionRequest>,
    ) -> Result<Response<Verdict>, Status> {
        Ok(Response::new(self.verdict(&request.into_inner()).await))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::judge::{JudgeError, Judgment};

    enum Fake {
        Answer(Judgment),
        Fail,
        Hang,
    }

    impl Judge for Fake {
        async fn judge(&self, _: &TransactionRequest) -> Result<Judgment, JudgeError> {
            match self {
                Fake::Answer(judgment) => Ok(judgment.clone()),
                Fake::Fail => Err("connection refused".into()),
                Fake::Hang => std::future::pending().await,
            }
        }
    }

    fn judgment(decision: judge::Decision, risk_score: u8) -> Judgment {
        Judgment {
            decision,
            risk_score,
            policy_ids: vec!["blocked-categories".into()],
            reasoning: "Crypto exchange.".into(),
        }
    }

    async fn verdict(fake: Fake) -> Verdict {
        Sentinel::new(fake, Duration::from_secs(10))
            .verdict(&TransactionRequest::default())
            .await
    }

    #[tokio::test]
    async fn passes_the_judgment_through() {
        let verdict = verdict(Fake::Answer(judgment(judge::Decision::Deny, 92))).await;
        assert_eq!(verdict.decision(), Decision::Deny);
        assert_eq!(verdict.risk_score, Some(92));
        assert_eq!(verdict.policy_ids, ["blocked-categories"]);
        assert_eq!(verdict.source(), Source::Model);
    }

    #[tokio::test]
    async fn caps_the_risk_score_at_100() {
        let verdict = verdict(Fake::Answer(judgment(judge::Decision::Deny, 250))).await;
        assert_eq!(verdict.risk_score, Some(100));
    }

    #[tokio::test]
    async fn sends_to_review_when_the_model_fails() {
        let verdict = verdict(Fake::Fail).await;
        assert_eq!(verdict.decision(), Decision::Review);
        assert_eq!(verdict.risk_score, None);
        assert_eq!(verdict.source(), Source::Fallback);
    }

    #[tokio::test(start_paused = true)]
    async fn sends_to_review_when_the_model_times_out() {
        let verdict = verdict(Fake::Hang).await;
        assert_eq!(verdict.decision(), Decision::Review);
        assert_eq!(verdict.source(), Source::Fallback);
    }
}
