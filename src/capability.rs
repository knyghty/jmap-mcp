//! JMAP capabilities that gate tools.

use serde::Serialize;

/// A JMAP capability that some tools need.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Capability {
    /// `urn:ietf:params:jmap:principals:availability`, for free/busy.
    Availability,
    /// `urn:ietf:params:jmap:calendars`.
    Calendars,
    /// `urn:ietf:params:jmap:contacts` (RFC 9610).
    Contacts,
    /// `urn:ietf:params:jmap:core`, which every server has.
    Core,
    /// `urn:ietf:params:jmap:mail`.
    Mail,
    /// `urn:ietf:params:jmap:sieve`, for filter scripts (RFC 9661).
    Sieve,
    /// `urn:ietf:params:jmap:submission`, which identities and sending need.
    Submission,
    /// `urn:ietf:params:jmap:vacationresponse`.
    Vacation,
}

impl Capability {
    /// Returns the capability URI.
    pub const fn uri(self) -> &'static str {
        match self {
            Self::Availability => "urn:ietf:params:jmap:principals:availability",
            Self::Calendars => "urn:ietf:params:jmap:calendars",
            Self::Contacts => "urn:ietf:params:jmap:contacts",
            Self::Core => "urn:ietf:params:jmap:core",
            Self::Mail => "urn:ietf:params:jmap:mail",
            Self::Submission => "urn:ietf:params:jmap:submission",
            Self::Sieve => "urn:ietf:params:jmap:sieve",
            Self::Vacation => "urn:ietf:params:jmap:vacationresponse",
        }
    }
}
