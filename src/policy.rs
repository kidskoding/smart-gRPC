use std::collections::HashSet;
use std::path::Path;

use serde::Deserialize;

use crate::decision::Decision;
use crate::proto::TransactionRequest;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub id: String,
    pub text: String,
    pub action: Decision,
    pub when: Option<Condition>,
}

/// Every field that is set has to hold for the condition to match.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Condition {
    pub currency: Option<String>,
    pub amount_over: Option<i64>,
    pub account_younger_than_days: Option<u32>,
    #[serde(default)]
    pub merchant_category_in: Vec<String>,
    pub abroad: Option<bool>,
}

#[derive(Debug, thiserror::Error)]
pub enum PolicyError {
    #[error("can't read {path}: {source}")]
    Read {
        path: String,
        source: std::io::Error,
    },
    #[error("{0}")]
    Parse(#[from] toml::de::Error),
    #[error("policy {0} is listed twice")]
    Duplicate(String),
    #[error("policy {0}: the action has to be review or deny")]
    Allow(String),
    #[error("policy {0}: `when` is empty, so it would match every payment")]
    EmptyCondition(String),
    #[error("policy {0}: `amount_over` needs a `currency`")]
    AmountWithoutCurrency(String),
}

pub fn load(path: impl AsRef<Path>) -> Result<Vec<Policy>, PolicyError> {
    let path = path.as_ref();
    let text = std::fs::read_to_string(path).map_err(|source| PolicyError::Read {
        path: path.display().to_string(),
        source,
    })?;
    parse(&text)
}

pub fn parse(text: &str) -> Result<Vec<Policy>, PolicyError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct File {
        policy: Vec<Policy>,
    }

    let policies = toml::from_str::<File>(text)?.policy;
    let mut ids = HashSet::new();
    for policy in &policies {
        if !ids.insert(&policy.id) {
            return Err(PolicyError::Duplicate(policy.id.clone()));
        }
        if policy.action == Decision::Allow {
            return Err(PolicyError::Allow(policy.id.clone()));
        }
        if let Some(when) = &policy.when {
            if when.is_empty() {
                return Err(PolicyError::EmptyCondition(policy.id.clone()));
            }
            if when.amount_over.is_some() && when.currency.is_none() {
                return Err(PolicyError::AmountWithoutCurrency(policy.id.clone()));
            }
        }
    }
    Ok(policies)
}

impl Policy {
    pub fn applies_to(&self, tx: &TransactionRequest) -> bool {
        self.when.as_ref().is_some_and(|when| when.matches(tx))
    }
}

impl Condition {
    fn is_empty(&self) -> bool {
        self.currency.is_none()
            && self.amount_over.is_none()
            && self.account_younger_than_days.is_none()
            && self.merchant_category_in.is_empty()
            && self.abroad.is_none()
    }

    fn matches(&self, tx: &TransactionRequest) -> bool {
        let currency = self
            .currency
            .as_ref()
            .is_none_or(|currency| currency.eq_ignore_ascii_case(&tx.currency));
        let amount = self.amount_over.is_none_or(|over| tx.amount_minor > over);
        let age = self
            .account_younger_than_days
            .is_none_or(|days| tx.account_age_days < days);
        let category = self.merchant_category_in.is_empty()
            || self
                .merchant_category_in
                .iter()
                .any(|category| category.eq_ignore_ascii_case(&tx.merchant_category));
        let abroad = self.abroad.is_none_or(|abroad| {
            !tx.country.is_empty()
                && !tx.home_country.is_empty()
                && abroad != tx.country.eq_ignore_ascii_case(&tx.home_country)
        });
        currency && amount && age && category && abroad
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn policy(when: &str) -> Policy {
        let text = format!("[[policy]]\nid = \"p\"\ntext = \"\"\naction = \"deny\"\nwhen = {when}");
        parse(&text).unwrap().remove(0)
    }

    #[test]
    fn the_shipped_policies_load() {
        let policies = load(concat!(env!("CARGO_MANIFEST_DIR"), "/policies.toml")).unwrap();
        assert!(!policies.is_empty());
    }

    #[test]
    fn every_field_has_to_hold() {
        let limit =
            policy("{ currency = \"USD\", amount_over = 100000, account_younger_than_days = 30 }");
        let new_account = TransactionRequest {
            account_age_days: 3,
            ..tx()
        };
        let big = TransactionRequest {
            amount_minor: 120_000,
            ..tx()
        };
        let both = TransactionRequest {
            amount_minor: 120_000,
            ..new_account.clone()
        };
        let euros = TransactionRequest {
            currency: "EUR".into(),
            ..both.clone()
        };

        assert!(!limit.applies_to(&new_account));
        assert!(!limit.applies_to(&big));
        assert!(limit.applies_to(&both));
        assert!(!limit.applies_to(&euros));
    }

    #[test]
    fn amount_over_is_strict() {
        let limit = policy("{ currency = \"USD\", amount_over = 100000 }");
        assert!(!limit.applies_to(&TransactionRequest {
            amount_minor: 100_000,
            ..tx()
        }));
        assert!(limit.applies_to(&TransactionRequest {
            amount_minor: 100_001,
            ..tx()
        }));
    }

    #[test]
    fn categories_ignore_case() {
        let blocked = policy("{ merchant_category_in = [\"crypto\"] }");
        assert!(blocked.applies_to(&TransactionRequest {
            merchant_category: "Crypto".into(),
            ..tx()
        }));
        assert!(!blocked.applies_to(&tx()));
    }

    #[test]
    fn abroad_needs_both_countries() {
        let abroad = policy("{ abroad = true }");
        assert!(abroad.applies_to(&TransactionRequest {
            country: "GB".into(),
            ..tx()
        }));
        assert!(!abroad.applies_to(&tx()));
        assert!(!abroad.applies_to(&TransactionRequest {
            home_country: String::new(),
            country: "GB".into(),
            ..tx()
        }));
    }

    #[test]
    fn a_policy_without_when_is_left_to_the_model() {
        let text = "[[policy]]\nid = \"p\"\ntext = \"Looks odd.\"\naction = \"review\"";
        assert!(!parse(text).unwrap()[0].applies_to(&tx()));
    }

    #[test]
    fn rejects_policies_that_cant_work() {
        let cases = [
            ("action = \"allow\"", "the action has to be review or deny"),
            ("action = \"deny\"\nwhen = {}", "would match every payment"),
            (
                "action = \"deny\"\nwhen = { amount_over = 5 }",
                "needs a `currency`",
            ),
            (
                "action = \"deny\"\nwhen = { amount_above = 5 }",
                "unknown field",
            ),
        ];
        for (rest, message) in cases {
            let text = format!("[[policy]]\nid = \"p\"\ntext = \"\"\n{rest}");
            let err = parse(&text).unwrap_err().to_string();
            assert!(err.contains(message), "{err}");
        }

        let twice = "[[policy]]\nid = \"p\"\ntext = \"\"\naction = \"deny\"\n".repeat(2);
        assert!(matches!(parse(&twice), Err(PolicyError::Duplicate(_))));
    }
}
