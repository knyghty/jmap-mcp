//! Tools about accounts.

use crate::{account, account::AccountInfo, server::JmapServer};
use rmcp::{ErrorData, handler::server::wrapper::Json, tool, tool_router};
use schemars::JsonSchema;
use serde::Serialize;

/// Result of `list_accounts`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct AccountList {
    /// Every account on every configured connection.
    pub accounts: Vec<AccountInfo>,
}

#[tool_router(router = account_router, vis = "pub")]
impl JmapServer {
    /// Lists the JMAP accounts this server can reach, including shared accounts.
    /// Each account shows its capabilities and the selector that other tools take as `account`.
    #[tool(annotations(read_only_hint = true, open_world_hint = false))]
    async fn list_accounts(&self) -> Result<Json<AccountList>, ErrorData> {
        Ok(Json(AccountList {
            accounts: account::list(self.connections()),
        }))
    }
}
