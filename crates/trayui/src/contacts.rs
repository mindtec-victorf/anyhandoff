//! Recent and favourite contacts, kept by the tray app.
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Contacts { pub recent: Vec<String>, pub favorites: Vec<String> }
