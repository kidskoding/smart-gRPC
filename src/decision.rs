use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::proto;

// Ordered from least to most strict, so `max` picks the stricter one.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Allow,
    Review,
    Deny,
}

impl From<Decision> for proto::Decision {
    fn from(decision: Decision) -> Self {
        match decision {
            Decision::Allow => Self::Allow,
            Decision::Review => Self::Review,
            Decision::Deny => Self::Deny,
        }
    }
}
