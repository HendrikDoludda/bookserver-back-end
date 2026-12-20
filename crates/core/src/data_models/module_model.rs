//! The bodies of `/modules`.

use serde::{Deserialize, Serialize};

/// A module compiled into the server, as `GET /api/v1/modules` lists it.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ModuleAnswer {
    pub name: &'static str,
    pub enabled: bool,
}

/// `PATCH /api/v1/modules/{name}`.
#[derive(Debug, Deserialize)]
pub struct ModuleSwitch {
    pub enabled: bool,
}
