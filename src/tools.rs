//! The tool catalog: what each tool needs and how it may change data.

mod account;
mod approve;
mod availability;
mod calendar;
mod compose;
mod contact;
mod email;
mod event;
mod mailbox;
mod organize;
mod raw;
mod rsvp;
mod send;
mod sieve;
mod vacation;

use crate::{capability::Capability, server::JmapServer};
use rmcp::handler::server::router::tool::ToolRouter;
use schemars::JsonSchema;
use serde::Deserialize;

/// Every tool the server knows.
pub const SPECS: &[ToolSpec] = &[
    ToolSpec {
        access: Access::Read,
        capability: Capability::Core,
        name: "list_accounts",
    },
    ToolSpec {
        access: Access::Read,
        capability: Capability::Mail,
        name: "list_mailboxes",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Mail,
        name: "create_mailbox",
    },
    ToolSpec {
        access: Access::Read,
        capability: Capability::Mail,
        name: "search_emails",
    },
    ToolSpec {
        access: Access::Read,
        capability: Capability::Mail,
        name: "get_email",
    },
    ToolSpec {
        access: Access::Read,
        capability: Capability::Mail,
        name: "get_thread",
    },
    ToolSpec {
        access: Access::Read,
        capability: Capability::Mail,
        name: "get_attachment",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Mail,
        name: "update_mailbox",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Mail,
        name: "delete_mailbox",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Mail,
        name: "update_emails",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Mail,
        name: "move_emails",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Mail,
        name: "delete_emails",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Mail,
        name: "create_draft",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Mail,
        name: "upload_attachment",
    },
    ToolSpec {
        access: Access::Read,
        capability: Capability::Submission,
        name: "list_identities",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Submission,
        name: "send_draft",
    },
    ToolSpec {
        access: Access::Read,
        capability: Capability::Submission,
        name: "list_scheduled",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Submission,
        name: "cancel_scheduled",
    },
    ToolSpec {
        access: Access::Read,
        capability: Capability::Vacation,
        name: "get_vacation",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Vacation,
        name: "set_vacation",
    },
    ToolSpec {
        access: Access::Read,
        capability: Capability::Sieve,
        name: "list_sieve_scripts",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Sieve,
        name: "save_sieve_script",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Sieve,
        name: "activate_sieve_script",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Sieve,
        name: "delete_sieve_script",
    },
    ToolSpec {
        access: Access::Read,
        capability: Capability::Calendars,
        name: "list_calendars",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Calendars,
        name: "create_calendar",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Calendars,
        name: "update_calendar",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Calendars,
        name: "delete_calendar",
    },
    ToolSpec {
        access: Access::Read,
        capability: Capability::Calendars,
        name: "search_events",
    },
    ToolSpec {
        access: Access::Read,
        capability: Capability::Calendars,
        name: "get_event",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Calendars,
        name: "create_event",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Calendars,
        name: "update_event",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Calendars,
        name: "delete_event",
    },
    ToolSpec {
        access: Access::Read,
        capability: Capability::Contacts,
        name: "list_address_books",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Contacts,
        name: "create_address_book",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Contacts,
        name: "update_address_book",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Contacts,
        name: "delete_address_book",
    },
    ToolSpec {
        access: Access::Read,
        capability: Capability::Contacts,
        name: "search_contacts",
    },
    ToolSpec {
        access: Access::Read,
        capability: Capability::Contacts,
        name: "get_contact",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Contacts,
        name: "create_contact",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Contacts,
        name: "update_contact",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Contacts,
        name: "delete_contact",
    },
    ToolSpec {
        access: Access::Read,
        capability: Capability::Availability,
        name: "get_availability",
    },
    ToolSpec {
        access: Access::Write,
        capability: Capability::Calendars,
        name: "rsvp_event",
    },
];

/// How a tool affects data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Reads data only.
    Read,
    /// Creates, changes or deletes data.
    Write,
}

/// Arguments shared by tools that only select an account.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AccountArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
}

/// What a tool needs and how it affects data.
#[derive(Clone, Copy, Debug)]
pub struct ToolSpec {
    /// How the tool affects data.
    pub access: Access,
    /// Capability that at least one account must have.
    pub capability: Capability,
    /// Tool name.
    pub name: &'static str,
}

/// Returns the router with every tool.
pub fn router() -> ToolRouter<JmapServer> {
    let mut router = JmapServer::account_router();
    router.merge(JmapServer::mailbox_router());
    router.merge(JmapServer::email_router());
    router.merge(JmapServer::organize_router());
    router.merge(JmapServer::compose_router());
    router.merge(JmapServer::send_router());
    router.merge(JmapServer::vacation_router());
    router.merge(JmapServer::sieve_router());
    router.merge(JmapServer::calendar_router());
    router.merge(JmapServer::event_router());
    router.merge(JmapServer::contact_router());
    router.merge(JmapServer::availability_router());
    router.merge(JmapServer::rsvp_router());
    router
}

/// Returns the catalog entry of a tool.
pub fn spec(name: &str) -> Option<&'static ToolSpec> {
    SPECS.iter().find(|candidate| candidate.name == name)
}

#[cfg(test)]
mod tests {
    use super::{SPECS, router, spec};
    use alloc::collections::BTreeSet;

    #[test]
    fn every_route_has_a_spec() {
        for tool in router().list_all() {
            assert!(spec(&tool.name).is_some(), "{} has no spec", tool.name);
        }
    }

    #[test]
    fn every_spec_has_a_route() {
        let routes: BTreeSet<String> = router()
            .list_all()
            .into_iter()
            .map(|tool| tool.name.to_string())
            .collect();
        for entry in SPECS {
            assert!(routes.contains(entry.name), "{} has no route", entry.name);
        }
    }

    #[test]
    fn annotations_match_access() {
        for tool in router().list_all() {
            let entry = spec(&tool.name).unwrap();
            let read_only = tool
                .annotations
                .as_ref()
                .and_then(|annotations| annotations.read_only_hint);
            assert_eq!(
                read_only,
                Some(entry.access == super::Access::Read),
                "{}",
                tool.name
            );
        }
    }
}
