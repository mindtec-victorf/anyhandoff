use serde::{Deserialize, Serialize};

/// Base64 of a sealed box: only the recipient's secret key opens it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(transparent)]
pub struct Sealed(pub String);
