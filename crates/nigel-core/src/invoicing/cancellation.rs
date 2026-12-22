//! What the emails sent after a cancellation reached: a withdrawn document or
//! a voided invoice. The cancellation is committed before any of them is
//! sent, so a failed email is reported here and never undoes it.

use serde::Serialize;

use crate::error::{NigelError, Result};
use crate::invoicing::gateway::Unavailable;
use crate::invoicing::mailgun::format_address;

/// The longest note a cancellation email may carry, in characters.
pub const CANCEL_NOTE_MAX_CHARS: usize = 1000;

/// The operator's own line for a cancellation email, trimmed; `None` for none.
pub fn clean_cancel_note(note: Option<&str>) -> Result<Option<String>> {
    let Some(note) = note.map(str::trim).filter(|n| !n.is_empty()) else {
        return Ok(None);
    };
    let count = note.chars().count();
    if count > CANCEL_NOTE_MAX_CHARS {
        return Err(NigelError::Invalid(format!(
            "A note may be at most {CANCEL_NOTE_MAX_CHARS} characters, got {count}."
        )));
    }
    Ok(Some(note.to_string()))
}

/// One person a cancellation email was for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Addressee {
    /// `signer`, `collaborator` or `cc` for a document; `to` or `cc` for an
    /// invoice.
    pub role: &'static str,
    pub name: Option<String>,
    pub email: String,
}

impl Addressee {
    pub fn address(&self) -> String {
        format_address(self.name.as_deref(), &self.email)
    }
}

/// Someone who should have been emailed and was not, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NotEmailed {
    #[serde(flatten)]
    pub addressee: Addressee,
    pub reason: String,
}

/// Who a cancellation emailed and who it could not.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CancellationEmails {
    pub emailed: Vec<Addressee>,
    pub not_emailed: Vec<NotEmailed>,
    /// The operator chose not to email anyone.
    pub skipped: bool,
    /// Messages about how the emails were written, such as a saved template
    /// that could not be read.
    pub notes: Vec<String>,
}

impl CancellationEmails {
    /// Nobody was emailed because the operator asked for no email.
    pub fn skipped() -> Self {
        Self {
            skipped: true,
            ..Self::default()
        }
    }

    /// Everyone in `who` was missed for the same `reason`.
    pub fn none_sent(who: Vec<Addressee>, reason: &str) -> Self {
        Self {
            not_emailed: who
                .into_iter()
                .map(|addressee| NotEmailed {
                    addressee,
                    reason: reason.to_string(),
                })
                .collect(),
            ..Self::default()
        }
    }

    /// Everyone in `who` was missed because there is no mailer.
    pub fn unavailable(who: Vec<Addressee>, unavailable: &Unavailable) -> Self {
        let reason = format!("{}; {}", unavailable.why(), unavailable.fix());
        Self::none_sent(who, &reason)
    }

    /// The sentences every front end prints after the cancellation: who was
    /// emailed, then a warning for each person who was not.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.skipped {
            out.push("No email was sent, as asked.".to_string());
            return out;
        }
        if !self.emailed.is_empty() {
            let names = self
                .emailed
                .iter()
                .map(Addressee::address)
                .collect::<Vec<_>>()
                .join(", ");
            out.push(format!("Emailed {names}."));
        }
        for missed in &self.not_emailed {
            out.push(format!(
                "Warning: {} was not emailed ({}). Let them know yourself.",
                missed.addressee.address(),
                missed.reason
            ));
        }
        out.extend(self.notes.iter().cloned());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pat() -> Addressee {
        Addressee {
            role: "signer",
            name: Some("Pat Example".into()),
            email: "pat@cedar.test".into(),
        }
    }

    #[test]
    fn a_note_is_trimmed_and_an_empty_one_is_none() {
        assert_eq!(clean_cancel_note(None).unwrap(), None);
        assert_eq!(clean_cancel_note(Some("   ")).unwrap(), None);
        assert_eq!(
            clean_cancel_note(Some(" A corrected version will follow. ")).unwrap(),
            Some("A corrected version will follow.".into())
        );
        let long = "x".repeat(CANCEL_NOTE_MAX_CHARS + 1);
        assert!(clean_cancel_note(Some(&long)).is_err());
    }

    #[test]
    fn the_lines_name_who_was_emailed_and_warn_for_who_was_not() {
        let report = CancellationEmails {
            emailed: vec![pat()],
            not_emailed: vec![NotEmailed {
                addressee: Addressee {
                    role: "cc",
                    name: None,
                    email: "ops@cedar.test".into(),
                },
                reason: "mailgun 500".into(),
            }],
            ..CancellationEmails::default()
        };
        assert_eq!(
            report.lines(),
            [
                "Emailed Pat Example <pat@cedar.test>.",
                "Warning: ops@cedar.test was not emailed (mailgun 500). Let them know yourself."
            ]
        );
        assert_eq!(
            CancellationEmails::skipped().lines(),
            ["No email was sent, as asked."]
        );
    }
}
