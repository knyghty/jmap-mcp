//! Errors that tools report to the MCP client.

use rmcp::ErrorData;

/// Converts a JMAP client error into an MCP tool error.
pub fn jmap(error: &jmap_client::Error) -> ErrorData {
    ErrorData::internal_error(format!("JMAP request failed: {error}"), None)
}

/// Returns an error for invalid tool arguments.
pub fn invalid<M>(message: M) -> ErrorData
where
    M: Into<String>,
{
    ErrorData::invalid_params(message.into(), None)
}
