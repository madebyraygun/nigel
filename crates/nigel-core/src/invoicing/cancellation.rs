//! What the emails sent after a cancellation reached: a withdrawn document or
//! a voided invoice. The cancellation is committed before any of them is
//! sent, so a failed email is reported here and never undoes it.

use serde::Serialize;

use crate::error::{NigelError, Result};
use crate::invoicing::email_templates::{EmailKind, SavedTemplate};
use crate::invoicing::gateway::Unavailable;
use crate::invoicing::greeting::{resolve_greeting, GreetingKind};
use crate::invoicing::mailgun::format_address;

/// How a cancellation email opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opening {
    /// "Hi" and the recipient's first name.
    Plain,
    /// No greeting at all.
    Without,
    /// The operator's own text, its placeholders unfilled.
    Custom(String),
}

impl Opening {
    /// The opening for `requested`: none asked for is the plain greeting, an
    /// empty one is no greeting, and anything else is checked as a greeting of
    /// `kind` is.
    pub fn from_request(requested: Option<&str>, kind: GreetingKind) -> Result<Self> {
        let Some(requested) = requested else {
            return Ok(Opening::Plain);
        };
        Ok(match resolve_greeting(Some(requested), "", kind)? {
            Some(text) => Opening::Custom(text),
            None => Opening::Without,
        })
    }

    /// The greeting as the email builders take it: `None` greets the
    /// recipient by name, and an empty one opens with none.
    pub fn as_greeting(&self) -> Option<&str> {
        match self {
            Opening::Plain => None,
            Opening::Without => Some(""),
            Opening::Custom(text) => Some(text),
        }
    }

    /// The opening as a confirmation shows it.
    pub fn describe(&self) -> String {
        match self {
            Opening::Plain => "Hi <their first name>,".to_string(),
            Opening::Without => "no greeting".to_string(),
            Opening::Custom(text) => text.clone(),
        }
    }
}

/// The labels of the saved templates among `kinds` whose body leaves out
/// `${placeholder}`, so what it would carry is dropped from that email. A
/// template with nothing saved, or one that cannot be read, goes out in the
/// built-in wording, which has every placeholder.
pub fn templates_without(
    conn: &rusqlite::Connection,
    kinds: &[EmailKind],
    placeholder: &str,
) -> Vec<&'static str> {
    let wanted = format!("${{{placeholder}}}");
    kinds
        .iter()
        .filter(|kind| {
            matches!(
                SavedTemplate::load(conn, **kind),
                Ok(SavedTemplate { body: Some(body), .. }) if !body.contains(&wanted)
            )
        })
        .map(|kind| kind.label())
        .collect()
}

/// What a confirmation says when saved templates leave out `${placeholder}`,
/// so `consequence` follows; `None` when none does.
pub fn missing_placeholder_caution(
    labels: &[&str],
    placeholder: &str,
    consequence: &str,
) -> Option<String> {
    if labels.is_empty() {
        return None;
    }
    let names = labels
        .iter()
        .map(|l| format!("\u{201c}{l}\u{201d}"))
        .collect::<Vec<_>>()
        .join(" and ");
    let has = if labels.len() == 1 { "has" } else { "have" };
    Some(format!(
        "Your saved {names} email{} {has} no ${{{placeholder}}}, so {consequence}. Add it in Settings \u{2192} Emails or with `nigel email set`.",
        if labels.len() == 1 { "" } else { "s" }
    ))
}

/// What a confirmation says when a saved template among `kinds` would drop
/// the note.
pub fn note_caution(conn: &rusqlite::Connection, kinds: &[EmailKind]) -> Option<String> {
    missing_placeholder_caution(
        &templates_without(conn, kinds, "note"),
        "note",
        "the note will not be in it",
    )
}

/// Refuse to email people other than the ones the operator was shown.
/// `shown` is the addresses as they were listed; `now` is who would be
/// emailed as the database stands.
pub fn ensure_shown(shown: &[String], now: &[Addressee]) -> Result<()> {
    let normal = |e: &str| e.trim().to_lowercase();
    let mut was: Vec<String> = shown.iter().map(|e| normal(e)).collect();
    let mut is: Vec<String> = now.iter().map(|a| normal(&a.email)).collect();
    was.sort();
    is.sort();
    if was == is {
        return Ok(());
    }
    let list = if now.is_empty() {
        "nobody".to_string()
    } else {
        now.iter()
            .map(Addressee::address)
            .collect::<Vec<_>>()
            .join(", ")
    };
    Err(NigelError::Conflict {
        code: "cancel_recipients_changed",
        message: format!(
            "Nothing was cancelled: who it would email changed after it was shown. It would now email {list}. Check them and try again."
        ),
    })
}

/// Whether a failed send certainly left no email behind: the mail service
/// refused it, or it could not be built. Anything else, such as a timeout,
/// may have been delivered.
pub fn definitely_not_sent(error: &NigelError) -> bool {
    matches!(error, NigelError::MailRefused(_) | NigelError::Invalid(_))
}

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

/// Someone who should have been emailed and may not have been, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NotEmailed {
    #[serde(flatten)]
    pub addressee: Addressee,
    pub reason: String,
    /// The send failed in a way that may still have delivered it, such as a
    /// timeout; the mail service's log says whether it went.
    pub unconfirmed: bool,
}

impl NotEmailed {
    /// `addressee` missed because of `error`.
    pub fn failed(addressee: Addressee, error: &NigelError) -> Self {
        Self {
            addressee,
            reason: error.to_string(),
            unconfirmed: !definitely_not_sent(error),
        }
    }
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
    /// Nobody was emailed because the operator asked for no email. Said only
    /// when there was somebody to email.
    pub fn skipped(had_people: bool) -> Self {
        Self {
            skipped: had_people,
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
                    unconfirmed: false,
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
            out.push(if missed.unconfirmed {
                format!(
                    "Warning: it is not confirmed that {} was emailed ({}). Mailgun's log says whether it went; if it did not, let them know yourself.",
                    missed.addressee.address(),
                    missed.reason
                )
            } else {
                format!(
                    "Warning: {} was not emailed ({}). Let them know yourself.",
                    missed.addressee.address(),
                    missed.reason
                )
            });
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
                unconfirmed: false,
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
            CancellationEmails::skipped(true).lines(),
            ["No email was sent, as asked."]
        );
        assert!(CancellationEmails::skipped(false).lines().is_empty());
    }

    #[test]
    fn a_timeout_is_unconfirmed_and_a_refusal_is_not() {
        let timed_out = NotEmailed::failed(
            pat(),
            &NigelError::Other("mailgun request: timed out".into()),
        );
        let refused = NotEmailed::failed(pat(), &NigelError::MailRefused("mailgun 400".into()));
        assert!(timed_out.unconfirmed);
        assert!(!refused.unconfirmed);
        let report = CancellationEmails {
            not_emailed: vec![timed_out],
            ..CancellationEmails::default()
        };
        assert_eq!(
            report.lines(),
            ["Warning: it is not confirmed that Pat Example <pat@cedar.test> was emailed (mailgun request: timed out). Mailgun's log says whether it went; if it did not, let them know yourself."]
        );
    }

    #[test]
    fn the_list_shown_must_be_the_list_emailed() {
        assert!(ensure_shown(&["PAT@cedar.test ".into()], &[pat()]).is_ok());
        let err = ensure_shown(&[], &[pat()]).unwrap_err();
        assert!(err
            .to_string()
            .contains("It would now email Pat Example <pat@cedar.test>."));
    }

    #[test]
    fn the_opening_is_plain_unless_a_message_is_given() {
        let plain = Opening::from_request(None, GreetingKind::Invoice).unwrap();
        assert_eq!(plain, Opening::Plain);
        assert_eq!(plain.as_greeting(), None);
        let without = Opening::from_request(Some(""), GreetingKind::Invoice).unwrap();
        assert_eq!(without.as_greeting(), Some(""));
        assert_eq!(without.describe(), "no greeting");
        let custom =
            Opening::from_request(Some("Hi ${firstName},"), GreetingKind::Invoice).unwrap();
        assert_eq!(custom.as_greeting(), Some("Hi ${firstName},"));
        assert!(Opening::from_request(Some("Hi ${nope}"), GreetingKind::Invoice).is_err());
    }
}
