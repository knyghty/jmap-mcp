//! Tools that manage address books and contacts (RFC 9610).

use crate::{
    account::{self, Target},
    capability::Capability,
    error,
    server::JmapServer,
    tools::{AccountArgs, calendar::Changed, raw},
};
use rmcp::{
    ErrorData,
    handler::server::wrapper::{Json, Parameters},
    tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Capabilities that contact methods use.
const USING: &[&str] = &["urn:ietf:params:jmap:core", "urn:ietf:params:jmap:contacts"];

/// Most contacts one search returns.
const MAX_CONTACTS: u64 = 200;

/// Address books, as the server describes them.
#[derive(Debug, Serialize, JsonSchema)]
pub struct AddressBookList {
    /// `AddressBook` objects.
    pub address_books: Vec<Value>,
}

/// Contacts, as `JSContact` cards.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ContactList {
    /// `ContactCard` objects.
    pub contacts: Vec<Value>,
}

/// Arguments of `create_address_book`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateAddressBookArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Description.
    pub description: Option<String>,
    /// Name.
    pub name: String,
}

/// Arguments of `create_contact`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateContactArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Address book ID from `list_address_books`. Omit it to use the default address book.
    pub address_book_id: Option<String>,
    /// `JSContact` `Card` object, such as `{"name": {"full": "Ada Lovelace"},
    /// "emails": {"e1": {"address": "ada@example.org"}}}`.
    pub card: Map<String, Value>,
}

/// Arguments of `delete_address_book`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteAddressBookArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Address book ID.
    pub id: String,
    /// Also delete the contacts in it. Without this, the server refuses to delete a book with contacts.
    #[serde(default)]
    pub remove_contacts: bool,
}

/// Arguments of a tool that acts on one contact.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContactArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Contact ID.
    pub id: String,
}

/// Arguments of `search_contacts`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchContactsArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Only contacts in this address book.
    pub address_book_id: Option<String>,
    /// Only contacts that contain this text in a name, email address, phone number or other field.
    pub text: Option<String>,
}

/// Arguments of `update_address_book`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateAddressBookArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// New description.
    pub description: Option<String>,
    /// Address book ID.
    pub id: String,
    /// New name.
    pub name: Option<String>,
}

/// Arguments of `update_contact`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateContactArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Contact ID.
    pub id: String,
    /// `JSContact` properties to set, such as `{"name/full": "Ada King"}`. Keys may be JSON
    /// pointers. A `null` value removes the property.
    pub patch: Map<String, Value>,
}

#[tool_router(router = contact_router, vis = "pub")]
impl JmapServer {
    /// Lists address books with their names and the user's rights.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn list_address_books(
        &self,
        Parameters(args): Parameters<AccountArgs>,
    ) -> Result<Json<AddressBookList>, ErrorData> {
        let target = resolve(self, args.account.as_deref())?;
        Ok(Json(AddressBookList {
            address_books: list(&target).await?,
        }))
    }

    /// Creates an address book.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = false
    ))]
    async fn create_address_book(
        &self,
        Parameters(args): Parameters<CreateAddressBookArgs>,
    ) -> Result<Json<Changed>, ErrorData> {
        let target = resolve(self, args.account.as_deref())?;
        let book = raw::fields([
            ("name", Some(json!(args.name))),
            ("description", args.description.map(Value::String)),
        ]);
        let response = set(&target, "AddressBook/set", json!({"create": {"new": book}})).await?;
        Ok(Json(Changed {
            id: raw::created(&response, "new")?,
        }))
    }

    /// Renames an address book or changes its description.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn update_address_book(
        &self,
        Parameters(args): Parameters<UpdateAddressBookArgs>,
    ) -> Result<Json<Changed>, ErrorData> {
        let target = resolve(self, args.account.as_deref())?;
        let patch = raw::fields([
            ("name", args.name.map(Value::String)),
            ("description", args.description.map(Value::String)),
        ]);
        let response = set(
            &target,
            "AddressBook/set",
            json!({"update": {&args.id: patch}}),
        )
        .await?;
        raw::updated(&response, &args.id)?;
        Ok(Json(Changed { id: args.id }))
    }

    /// Deletes an address book.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = true,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn delete_address_book(
        &self,
        Parameters(args): Parameters<DeleteAddressBookArgs>,
    ) -> Result<Json<Changed>, ErrorData> {
        let target = resolve(self, args.account.as_deref())?;
        let response = set(
            &target,
            "AddressBook/set",
            json!({"destroy": [&args.id], "onDestroyRemoveContents": args.remove_contacts}),
        )
        .await?;
        raw::destroyed(&response, &args.id)?;
        Ok(Json(Changed { id: args.id }))
    }

    /// Searches contacts by text and address book.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn search_contacts(
        &self,
        Parameters(args): Parameters<SearchContactsArgs>,
    ) -> Result<Json<ContactList>, ErrorData> {
        let target = resolve(self, args.account.as_deref())?;
        let filter = raw::fields([
            ("inAddressBook", args.address_book_id.map(Value::String)),
            ("text", args.text.map(Value::String)),
        ]);
        let query = raw::fields([
            ("filter", Some(Value::Object(filter))),
            ("limit", Some(json!(MAX_CONTACTS))),
        ]);
        let found = raw::call(&target, USING, "ContactCard/query", query).await?;
        let ids = found.get("ids").cloned().unwrap_or_else(|| json!([]));
        Ok(Json(ContactList {
            contacts: get(&target, ids).await?,
        }))
    }

    /// Returns one contact as a `JSContact` card.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn get_contact(
        &self,
        Parameters(args): Parameters<ContactArgs>,
    ) -> Result<Json<ContactList>, ErrorData> {
        let target = resolve(self, args.account.as_deref())?;
        let contacts = get(&target, json!([args.id])).await?;
        if contacts.is_empty() {
            return Err(error::invalid(format!("no contact has the ID {}", args.id)));
        }
        Ok(Json(ContactList { contacts }))
    }

    /// Creates a contact.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = false
    ))]
    async fn create_contact(
        &self,
        Parameters(mut args): Parameters<CreateContactArgs>,
    ) -> Result<Json<Changed>, ErrorData> {
        let target = resolve(self, args.account.as_deref())?;
        if !args.card.contains_key("addressBookIds") {
            let book = match args.address_book_id {
                Some(id) => id,
                None => default_book(&target).await?,
            };
            args.card
                .insert("addressBookIds".to_owned(), json!({ book: true }));
        }
        args.card.entry("@type").or_insert_with(|| json!("Card"));
        args.card.entry("version").or_insert_with(|| json!("1.0"));
        let response = set(
            &target,
            "ContactCard/set",
            json!({"create": {"new": args.card}}),
        )
        .await?;
        Ok(Json(Changed {
            id: raw::created(&response, "new")?,
        }))
    }

    /// Changes a contact.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn update_contact(
        &self,
        Parameters(args): Parameters<UpdateContactArgs>,
    ) -> Result<Json<Changed>, ErrorData> {
        let target = resolve(self, args.account.as_deref())?;
        let response = set(
            &target,
            "ContactCard/set",
            json!({"update": {&args.id: args.patch}}),
        )
        .await?;
        raw::updated(&response, &args.id)?;
        Ok(Json(Changed { id: args.id }))
    }

    /// Deletes a contact.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = true,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn delete_contact(
        &self,
        Parameters(args): Parameters<ContactArgs>,
    ) -> Result<Json<Changed>, ErrorData> {
        let target = resolve(self, args.account.as_deref())?;
        let response = set(&target, "ContactCard/set", json!({"destroy": [&args.id]})).await?;
        raw::destroyed(&response, &args.id)?;
        Ok(Json(Changed { id: args.id }))
    }
}

/// Returns the ID of the default address book, or of the first one.
async fn default_book(target: &Target<'_>) -> Result<String, ErrorData> {
    let books = list(target).await?;
    books
        .iter()
        .find(|found| found.get("isDefault") == Some(&Value::Bool(true)))
        .or_else(|| books.first())
        .and_then(|found| found.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| error::invalid("the account has no address book; call create_address_book"))
}

/// Fetches contacts by ID.
async fn get(target: &Target<'_>, ids: Value) -> Result<Vec<Value>, ErrorData> {
    let response = raw::call(
        target,
        USING,
        "ContactCard/get",
        raw::fields([("ids", Some(ids))]),
    )
    .await?;
    Ok(response
        .get("list")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

/// Fetches every address book.
async fn list(target: &Target<'_>) -> Result<Vec<Value>, ErrorData> {
    let response = raw::call(target, USING, "AddressBook/get", Map::new()).await?;
    Ok(response
        .get("list")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

/// Picks the account for a contact tool.
fn resolve<'server>(
    server: &'server JmapServer,
    selector: Option<&str>,
) -> Result<Target<'server>, ErrorData> {
    account::resolve(server.connections(), selector, Capability::Contacts)
}

/// Calls a `/set` method with the given arguments.
async fn set(target: &Target<'_>, method: &str, arguments: Value) -> Result<Value, ErrorData> {
    let Value::Object(map) = arguments else {
        return Ok(Value::Null);
    };
    raw::call(target, USING, method, map).await
}
