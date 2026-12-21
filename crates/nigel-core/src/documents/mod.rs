//! Documents: a filed PDF, sent to one signer and any collaborators, answered
//! online or recorded by hand, revised and countersigned. An acceptance is a
//! simple electronic signature with an audit trail: a typed name, an explicit
//! consent, a time, an IP and a user agent, bound to a SHA-256 checksum of the
//! exact PDF.
#[cfg(test)]
mod cc_tests;
pub mod execute;
pub mod guards;
pub mod kinds;
pub mod lifecycle;
pub mod model;
#[cfg(test)]
mod race_tests;
pub mod record;
pub mod remind;
pub mod render;
pub mod replace;
pub mod send;
pub mod signing_record;
pub mod status;
pub mod store;
pub mod sync;
#[cfg(any(test, feature = "testutil"))]
pub mod testing;
pub mod wire;
pub mod withdraw_notice;
