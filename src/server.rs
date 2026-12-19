//! The MCP server handler.

use crate::{account, confirm::Confirmations, connection::Connection, policy::Policy, tools};
use alloc::sync::Arc;
use core::future::{Future, ready};
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    handler::server::{common::reject_cursor, router::tool::ToolRouter, tool::ToolCallContext},
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
        ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    },
    service::{MaybeSendFuture, RequestContext},
};

/// Instructions sent to MCP clients when they connect.
const INSTRUCTIONS: &str = "Tools for mail, calendars and contacts on JMAP servers. \
Call list_accounts first when more than one account may exist. \
Every tool takes an optional account selector and otherwise uses the primary account.";

/// Serves the JMAP tools that the connected servers and the policy allow.
#[derive(Clone)]
pub struct JmapServer {
    /// Whether the user must approve each message before it is sent.
    confirm_sends: bool,
    /// Send tokens issued and not yet used.
    confirmations: Arc<Confirmations>,
    /// Connections to JMAP servers.
    connections: Arc<[Connection]>,
    /// Routes for the exposed tools.
    tool_router: ToolRouter<Self>,
}

impl JmapServer {
    /// Returns whether the user must approve each message before it is sent.
    pub const fn confirm_sends(&self) -> bool {
        self.confirm_sends
    }

    /// Returns the send tokens issued and not yet used.
    pub fn confirmations(&self) -> &Confirmations {
        &self.confirmations
    }

    /// Returns the connections that tools act on.
    pub fn connections(&self) -> &[Connection] {
        &self.connections
    }

    /// Builds the server and removes every tool that the policy hides or no account supports.
    pub fn new(connections: Vec<Connection>, policy: &Policy, confirm_sends: bool) -> Self {
        let mut router = tools::router();
        for tool in router.list_all() {
            let keep = tools::spec(&tool.name).is_some_and(|spec| {
                policy.allows(spec) && account::any_supports(&connections, spec.capability)
            });
            if !keep {
                router.remove_route(&tool.name);
            }
        }
        Self {
            confirm_sends,
            confirmations: Arc::default(),
            connections: connections.into(),
            tool_router: router,
        }
    }
}

impl ServerHandler for JmapServer {
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let known = self.tool_router.has_route(&request.name);
        match self
            .tool_router
            .call(ToolCallContext::new(self, request, context))
            .await
        {
            Err(failure) if known => {
                Ok(CallToolResult::error(vec![ContentBlock::text(failure.message)]).into())
            }
            other => other,
        }
    }

    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                env!("CARGO_PKG_NAME"),
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(INSTRUCTIONS)
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.tool_router.get(name).cloned()
    }

    fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListToolsResult, ErrorData>> + MaybeSendFuture + '_ {
        ready(reject_cursor(request.as_ref()).map(|()| ListToolsResult {
            tools: self.tool_router.list_all(),
            ..ListToolsResult::default()
        }))
    }
}
