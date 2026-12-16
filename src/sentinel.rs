use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use tonic::{Request, Response, Status};

use crate::decision::Decision;
use crate::judge::Judge;
use crate::policy::Policy;
use crate::proto::smart_sentinel_server::SmartSentinel;
use crate::proto::{self, Source, TransactionRequest, Verdict};

/// Runs the rule checks, then asks the model. The model can make a decision
/// stricter than the rules found but never looser.
pub struct Sentinel<J> {
    policies: Vec<Policy>,
    judge: Option<J>,
    timeout: Duration,
}

impl<J: Judge> Sentinel<J> {
    pub fn new(policies: Vec<Policy>, judge: Option<J>, timeout: Duration) -> Self {
        Self {
            policies,
            judge,
            timeout,
        }
    }

    pub async fn verdict(&self, tx: &TransactionRequest) -> Verdict {
        let matched: Vec<&Policy> = self.policies.iter().filter(|p| p.applies_to(tx)).collect();
        let floor = matched
            .iter()
            .map(|p| p.action)
            .max()
            .unwrap_or(Decision::Allow);
        let matched_ids: Vec<&str> = matched.iter().map(|p| p.id.as_str()).collect();
        let rules = || {
            let reasoning = if matched.is_empty() {
                "No policy applies.".to_owned()
            } else {
                matched
                    .iter()
                    .map(|p| p.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            verdict(floor, None, &matched_ids, reasoning, Source::Rules)
        };

        let Some(judge) = &self.judge else {
            return rules();
        };
        if floor == Decision::Deny {
            return rules();
        }

        let failure = match tokio::time::timeout(self.timeout, judge.judge(tx, &matched_ids)).await
        {
            Ok(Ok(judgment)) => {
                let risk_score = Some(judgment.risk_score.min(100).into());
                let known = judgment
                    .policy_ids
                    .iter()
                    .filter(|id| self.policies.iter().any(|p| &p.id == *id))
                    .map(String::as_str);
                let ids: Vec<&str> = matched_ids.iter().copied().chain(known).collect();
                return if floor > judgment.decision {
                    Verdict {
                        risk_score,
                        policy_ids: dedup(&ids),
                        ..rules()
                    }
                } else {
                    verdict(
                        judgment.decision,
                        risk_score,
                        &ids,
                        judgment.reasoning,
                        Source::Model,
                    )
                };
            }
            Ok(Err(err)) => {
                tracing::warn!(user_id = tx.user_id, %err, "model failed");
                "The model couldn't judge this payment"
            }
            Err(_) => {
                tracing::warn!(user_id = tx.user_id, "model timed out");
                "The model didn't answer in time"
            }
        };
        verdict(
            floor.max(Decision::Review),
            None,
            &matched_ids,
            format!("{failure}, so it goes to review."),
            Source::Fallback,
        )
    }
}

fn verdict(
    decision: Decision,
    risk_score: Option<u32>,
    policy_ids: &[&str],
    reasoning: String,
    source: Source,
) -> Verdict {
    Verdict {
        decision: proto::Decision::from(decision).into(),
        risk_score,
        policy_ids: dedup(policy_ids),
        reasoning,
        source: source.into(),
    }
}

fn dedup(ids: &[impl AsRef<str>]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    ids.iter()
        .map(AsRef::as_ref)
        .filter(|id| seen.insert(*id))
        .map(str::to_owned)
        .collect()
}

fn validate(tx: &TransactionRequest) -> Result<(), Status> {
    if tx.user_id.trim().is_empty() {
        return Err(Status::invalid_argument("user_id is required"));
    }
    if tx.amount_minor < 0 {
        return Err(Status::invalid_argument("amount_minor can't be negative"));
    }
    if tx.currency.len() != 3 || !tx.currency.bytes().all(|b| b.is_ascii_alphabetic()) {
        return Err(Status::invalid_argument(
            "currency has to be a three-letter ISO 4217 code",
        ));
    }
    Ok(())
}

#[tonic::async_trait]
impl<J: Judge> SmartSentinel for Sentinel<J> {
    async fn inspect(
        &self,
        request: Request<TransactionRequest>,
    ) -> Result<Response<Verdict>, Status> {
        let tx = request.into_inner();
        validate(&tx)?;
        let started = Instant::now();
        let verdict = self.verdict(&tx).await;
        tracing::info!(
            user_id = tx.user_id,
            decision = ?verdict.decision(),
            source = ?verdict.source(),
            policies = ?verdict.policy_ids,
            elapsed_ms = started.elapsed().as_millis(),
            "inspected",
        );
        Ok(Response::new(verdict))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::judge::{JudgeError, Judgment};
    use crate::policy;

    enum Answer {
        Judgment(Judgment),
        Fail,
        Hang,
    }

    struct Fake {
        answer: Answer,
        calls: AtomicUsize,
    }

    impl Judge for Fake {
        async fn judge(&self, _: &TransactionRequest, _: &[&str]) -> Result<Judgment, JudgeError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            match &self.answer {
                Answer::Judgment(judgment) => Ok(judgment.clone()),
                Answer::Fail => Err("connection refused".into()),
                Answer::Hang => std::future::pending().await,
            }
        }
    }

    fn sentinel(answer: Answer) -> Sentinel<Fake> {
        let policies = policy::load(concat!(env!("CARGO_MANIFEST_DIR"), "/policies.toml")).unwrap();
        let fake = Fake {
            answer,
            calls: AtomicUsize::new(0),
        };
        Sentinel::new(policies, Some(fake), Duration::from_secs(10))
    }

    fn says(decision: Decision, policy_ids: &[&str]) -> Answer {
        Answer::Judgment(Judgment {
            decision,
            risk_score: 70,
            policy_ids: policy_ids.iter().map(|id| id.to_string()).collect(),
            reasoning: "From the model.".into(),
        })
    }

    fn tx() -> TransactionRequest {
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

    fn crypto() -> TransactionRequest {
        TransactionRequest {
            merchant_category: "crypto".into(),
            ..tx()
        }
    }

    fn abroad() -> TransactionRequest {
        TransactionRequest {
            country: "GB".into(),
            ..tx()
        }
    }

    #[tokio::test]
    async fn a_rule_deny_skips_the_model() {
        let sentinel = sentinel(says(Decision::Allow, &[]));
        let verdict = sentinel.verdict(&crypto()).await;
        assert_eq!(verdict.decision(), proto::Decision::Deny);
        assert_eq!(verdict.source(), Source::Rules);
        assert_eq!(verdict.policy_ids, ["blocked-categories"]);
        assert_eq!(
            sentinel
                .judge
                .as_ref()
                .unwrap()
                .calls
                .load(Ordering::SeqCst),
            0
        );
    }

    #[tokio::test]
    async fn the_model_can_make_it_stricter() {
        let verdict = sentinel(says(Decision::Deny, &["disguised-merchant"]))
            .verdict(&tx())
            .await;
        assert_eq!(verdict.decision(), proto::Decision::Deny);
        assert_eq!(verdict.source(), Source::Model);
        assert_eq!(verdict.risk_score, Some(70));
        assert_eq!(verdict.policy_ids, ["disguised-merchant"]);
    }

    #[tokio::test]
    async fn the_model_cant_make_it_looser() {
        let verdict = sentinel(says(Decision::Allow, &[]))
            .verdict(&abroad())
            .await;
        assert_eq!(verdict.decision(), proto::Decision::Review);
        assert_eq!(verdict.source(), Source::Rules);
        assert_eq!(verdict.risk_score, Some(70));
        assert_eq!(verdict.policy_ids, ["abroad"]);
    }

    #[tokio::test]
    async fn drops_policy_ids_the_model_made_up() {
        let verdict = sentinel(says(Decision::Review, &["abroad", "vibes"]))
            .verdict(&abroad())
            .await;
        assert_eq!(verdict.policy_ids, ["abroad"]);
    }

    #[tokio::test]
    async fn caps_the_risk_score_at_100() {
        let answer = Answer::Judgment(Judgment {
            decision: Decision::Allow,
            risk_score: 250,
            policy_ids: Vec::new(),
            reasoning: String::new(),
        });
        assert_eq!(sentinel(answer).verdict(&tx()).await.risk_score, Some(100));
    }

    #[tokio::test]
    async fn sends_to_review_when_the_model_fails() {
        let verdict = sentinel(Answer::Fail).verdict(&tx()).await;
        assert_eq!(verdict.decision(), proto::Decision::Review);
        assert_eq!(verdict.risk_score, None);
        assert_eq!(verdict.source(), Source::Fallback);
    }

    #[tokio::test(start_paused = true)]
    async fn sends_to_review_when_the_model_times_out() {
        let verdict = sentinel(Answer::Hang).verdict(&abroad()).await;
        assert_eq!(verdict.decision(), proto::Decision::Review);
        assert_eq!(verdict.source(), Source::Fallback);
        assert_eq!(verdict.policy_ids, ["abroad"]);
    }

    #[tokio::test]
    async fn rules_alone_decide_without_a_model() {
        let policies = policy::load(concat!(env!("CARGO_MANIFEST_DIR"), "/policies.toml")).unwrap();
        let sentinel = Sentinel::<Fake>::new(policies, None, Duration::from_secs(10));
        let allowed = sentinel.verdict(&tx()).await;
        assert_eq!(allowed.decision(), proto::Decision::Allow);
        assert_eq!(allowed.source(), Source::Rules);
        assert_eq!(
            sentinel.verdict(&abroad()).await.decision(),
            proto::Decision::Review
        );
    }

    #[test]
    fn rejects_bad_requests() {
        assert!(validate(&tx()).is_ok());
        for bad in [
            TransactionRequest {
                user_id: " ".into(),
                ..tx()
            },
            TransactionRequest {
                amount_minor: -1,
                ..tx()
            },
            TransactionRequest {
                currency: "US".into(),
                ..tx()
            },
            TransactionRequest {
                currency: "U$D".into(),
                ..tx()
            },
        ] {
            assert_eq!(
                validate(&bad).unwrap_err().code(),
                tonic::Code::InvalidArgument
            );
        }
    }
}
