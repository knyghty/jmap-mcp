//! Read-only mode and the tool allowlist.

use crate::tools::{Access, ToolSpec};

/// Decides which tools the server may expose.
#[derive(Debug, Default)]
pub struct Policy {
    /// Tool name patterns to expose. Empty means every tool.
    allow: Vec<String>,
    /// Whether tools that change data are hidden.
    read_only: bool,
}

impl Policy {
    /// Returns whether the policy exposes the tool.
    pub fn allows(&self, spec: &ToolSpec) -> bool {
        if self.read_only && spec.access != Access::Read {
            return false;
        }
        self.allow.is_empty() || self.allow.iter().any(|pattern| matches(pattern, spec.name))
    }

    /// Builds a policy from the read-only flag and the allowlist patterns.
    pub const fn new(read_only: bool, allow: Vec<String>) -> Self {
        Self { allow, read_only }
    }
}

/// Returns whether a tool name matches an exact name or a prefix pattern that ends in `*`.
fn matches(pattern: &str, name: &str) -> bool {
    pattern
        .strip_suffix('*')
        .map_or_else(|| pattern == name, |prefix| name.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::Policy;
    use crate::{
        capability::Capability,
        tools::{Access, ToolSpec},
    };

    const READ: ToolSpec = ToolSpec {
        access: Access::Read,
        capability: Capability::Mail,
        name: "list_mailboxes",
    };
    const WRITE: ToolSpec = ToolSpec {
        access: Access::Write,
        capability: Capability::Mail,
        name: "create_mailbox",
    };

    #[test]
    fn default_allows_everything() {
        let policy = Policy::default();
        assert!(policy.allows(&READ));
        assert!(policy.allows(&WRITE));
    }

    #[test]
    fn read_only_hides_writes() {
        let policy = Policy::new(true, Vec::new());
        assert!(policy.allows(&READ));
        assert!(!policy.allows(&WRITE));
    }

    #[test]
    fn allowlist_matches_names_and_prefixes() {
        let exact = Policy::new(false, vec!["create_mailbox".to_owned()]);
        assert!(!exact.allows(&READ));
        assert!(exact.allows(&WRITE));
        let prefix = Policy::new(false, vec!["list_*".to_owned()]);
        assert!(prefix.allows(&READ));
        assert!(!prefix.allows(&WRITE));
    }
}
