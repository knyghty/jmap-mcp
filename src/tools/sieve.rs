//! Tools that manage Sieve filter scripts.

use crate::{
    account::{self, Target},
    capability::Capability,
    error,
    server::JmapServer,
    tools::AccountArgs,
};
use jmap_client::core::set::SetObject as _;
use rmcp::{
    ErrorData,
    handler::server::wrapper::{Json, Parameters},
    tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Largest Sieve script that `list_sieve_scripts` reads.
const MAX_SCRIPT_BYTES: usize = 1024 * 1024;

/// Arguments of `activate_sieve_script`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ActivateSieveArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Script ID to make the active one. Omit it to turn every script off.
    pub id: Option<String>,
}

/// Arguments of `delete_sieve_script`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteSieveArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Script ID. The active script cannot be deleted.
    pub id: String,
}

/// Arguments of `save_sieve_script`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveSieveArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Make this the active script once saved.
    #[serde(default)]
    pub activate: bool,
    /// The script, in the Sieve language (RFC 5228).
    pub content: String,
    /// Script ID to replace. Omit it to create a script.
    pub id: Option<String>,
    /// Script name. Needed to create a script.
    pub name: Option<String>,
}

/// A Sieve script.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Script {
    /// Whether the server runs this script on incoming mail.
    pub active: bool,
    /// The script.
    pub content: String,
    /// Script ID.
    pub id: String,
    /// Script name.
    pub name: Option<String>,
}

/// Result of `list_sieve_scripts`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ScriptList {
    /// Every script of the account.
    pub scripts: Vec<Script>,
}

/// Result of a tool that changes one script.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ScriptChanged {
    /// Script ID.
    pub id: Option<String>,
}

#[tool_router(router = sieve_router, vis = "pub")]
impl JmapServer {
    /// Lists the Sieve filter scripts, with their content.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn list_sieve_scripts(
        &self,
        Parameters(args): Parameters<AccountArgs>,
    ) -> Result<Json<ScriptList>, ErrorData> {
        let target = resolve(self, args.account.as_deref())?;
        let mut request = target
            .connection
            .client
            .build()
            .account_id(&target.account_id);
        request.get_sieve_script();
        let found = request
            .send_get_sieve_script()
            .await
            .map_err(|failure| error::jmap(&failure))?
            .take_list();
        let mut scripts = Vec::with_capacity(found.len());
        for script in found {
            let bytes = target
                .connection
                .download(
                    &target.account_id,
                    script.blob_id().unwrap_or_default(),
                    MAX_SCRIPT_BYTES,
                )
                .await
                .map_err(|failure| error::invalid(format!("{failure:#}")))?;
            scripts.push(Script {
                active: script.is_active(),
                content: String::from_utf8_lossy(&bytes).into_owned(),
                id: script.id().unwrap_or_default().to_owned(),
                name: script.name().map(str::to_owned),
            });
        }
        Ok(Json(ScriptList { scripts }))
    }

    /// Creates or replaces a Sieve filter script. The server rejects a script with errors.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = true,
        idempotent_hint = false,
        open_world_hint = false
    ))]
    async fn save_sieve_script(
        &self,
        Parameters(args): Parameters<SaveSieveArgs>,
    ) -> Result<Json<ScriptChanged>, ErrorData> {
        if args.id.is_none() && args.name.is_none() {
            return Err(error::invalid("give a name to create a script"));
        }
        let target = resolve(self, args.account.as_deref())?;
        let blob_id = target
            .connection
            .client
            .upload(
                Some(&target.account_id),
                args.content.into_bytes(),
                Some("application/sieve"),
            )
            .await
            .map_err(|failure| error::jmap(&failure))?
            .take_blob_id();
        let mut request = target
            .connection
            .client
            .build()
            .account_id(&target.account_id);
        let scripts = request.set_sieve_script();
        if let Some(id) = args.id {
            let script = scripts.update(&id);
            script.blob_id(blob_id);
            if let Some(name) = args.name {
                script.name(name);
            }
            if args.activate {
                scripts.arguments().on_success_activate_script_id(&id);
            }
            request
                .send_set_sieve_script()
                .await
                .and_then(|mut response| response.updated(&id))
                .map_err(|failure| error::jmap(&failure))?;
            return Ok(Json(ScriptChanged { id: Some(id) }));
        }
        let create_id = scripts
            .create()
            .name(args.name.unwrap_or_default())
            .blob_id(blob_id)
            .create_id()
            .ok_or_else(|| error::invalid("the client produced no creation ID"))?;
        if args.activate {
            scripts.arguments().on_success_activate_script(&create_id);
        }
        let created = request
            .send_set_sieve_script()
            .await
            .and_then(|mut response| response.created(&create_id))
            .map_err(|failure| error::jmap(&failure))?;
        Ok(Json(ScriptChanged {
            id: created.id().map(str::to_owned),
        }))
    }

    /// Makes one Sieve script the active one, or turns every script off.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn activate_sieve_script(
        &self,
        Parameters(args): Parameters<ActivateSieveArgs>,
    ) -> Result<Json<ScriptChanged>, ErrorData> {
        let target = resolve(self, args.account.as_deref())?;
        let mut request = target
            .connection
            .client
            .build()
            .account_id(&target.account_id);
        let arguments = request.set_sieve_script().arguments();
        if let Some(id) = &args.id {
            arguments.on_success_activate_script_id(id);
        } else {
            arguments.on_success_deactivate_script(true);
        }
        request
            .send_set_sieve_script()
            .await
            .and_then(|response| response.unwrap_update_errors())
            .map_err(|failure| error::jmap(&failure))?;
        Ok(Json(ScriptChanged { id: args.id }))
    }

    /// Deletes a Sieve script. Turn it off first if it is the active one.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = true,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn delete_sieve_script(
        &self,
        Parameters(args): Parameters<DeleteSieveArgs>,
    ) -> Result<Json<ScriptChanged>, ErrorData> {
        let target = resolve(self, args.account.as_deref())?;
        let mut request = target
            .connection
            .client
            .build()
            .account_id(&target.account_id);
        request.set_sieve_script().destroy([args.id.as_str()]);
        request
            .send_set_sieve_script()
            .await
            .and_then(|mut response| response.destroyed(&args.id))
            .map_err(|failure| error::jmap(&failure))?;
        Ok(Json(ScriptChanged { id: Some(args.id) }))
    }
}

/// Picks the account for a Sieve tool.
fn resolve<'server>(
    server: &'server JmapServer,
    selector: Option<&str>,
) -> Result<Target<'server>, ErrorData> {
    account::resolve(server.connections(), selector, Capability::Sieve)
}
