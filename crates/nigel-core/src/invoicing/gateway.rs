use crate::documents::signing_record::Redacted;
use crate::error::Result;
use crate::models::{Client, Invoice};

#[derive(Debug, Clone)]
pub struct PaymentLink {
    pub id: String,
    pub url: String,
}

#[derive(Debug, Clone)]
pub struct PaidSession {
    pub session_id: String,
    pub amount: f64,
    /// When the gateway recorded the checkout session, in Unix seconds — the
    /// day the client paid, which is not the day a sync happens to run.
    ///
    /// `Option` because a gateway that answers without one is a fact `sync`
    /// handles, and because every fake in the test modules builds this by hand.
    pub paid_at: Option<i64>,
}

/// A payment link's checkout sessions that carry money: those that have
/// settled, those whose payment is still in progress, such as a bank debit
/// that takes days to clear, and those whose payment's state could not be
/// read. A session whose payment failed or was cancelled is in none of them.
#[derive(Debug, Clone, Default)]
pub struct CheckoutSessions {
    pub paid: Vec<PaidSession>,
    pub processing: Vec<PaidSession>,
    /// The ids of sessions Stripe left unpaid without saying how their
    /// payment stands.
    pub unreadable: Vec<String>,
}

pub trait PaymentGateway {
    fn create_payment_link(&self, invoice: &Invoice, client: &Client) -> Result<PaymentLink>;
    fn paid_sessions(&self, payment_link_id: &str) -> Result<Vec<PaidSession>>;
    /// The settled and the still-processing sessions, asked before a void.
    /// Stripe answers both in one request; a gateway that cannot tell a
    /// processing payment apart reports none.
    fn checkout_sessions(&self, payment_link_id: &str) -> Result<CheckoutSessions> {
        Ok(CheckoutSessions {
            paid: self.paid_sessions(payment_link_id)?,
            ..CheckoutSessions::default()
        })
    }
    /// Stop a payment link taking money.
    ///
    /// A link outlives the invoice it was made for: voiding an invoice in Nigel
    /// leaves the URL a client was emailed as chargeable as it ever was, and a
    /// payment taken through it would land against an invoice `sync` no longer
    /// polls. The gateway's own word for this is what a deactivation must be —
    /// a link cannot be un-deactivated, which is why nothing calls it except
    /// void.
    fn deactivate_payment_link(&self, payment_link_id: &str) -> Result<()>;
}

/// Publishes a document's PDF and its per-recipient pages under the `d/` layout.
pub trait DocumentPublisher {
    /// Write one version of the PDF and answer its address.
    fn publish_pdf(&self, token: &str, version: i64, pdf: &[u8]) -> Result<String>;
    /// Write one recipient's page and answer its address.
    fn publish_page(&self, token: &str, recipient_token: &str, html: &[u8]) -> Result<String>;
    /// Write an executed version's redacted signing record beside its PDF,
    /// saved as `filename` when downloaded, and answer its address.
    fn publish_signing_record(
        &self,
        token: &str,
        version: i64,
        filename: &str,
        pdf: &Redacted,
    ) -> Result<String>;
    /// Write an executed version's signed PDF with its redacted signing record
    /// appended, beside its PDF, saved as `filename` when downloaded, and
    /// answer its address.
    fn publish_executed_copy(
        &self,
        token: &str,
        version: i64,
        filename: &str,
        pdf: &Redacted,
    ) -> Result<String>;
    /// The address every published document object is served under.
    fn public_base(&self) -> &str;
}

/// Reads the Worker's responses and writes the manifest it checks them against.
pub trait ResponseSource {
    /// The response object's body as stored, unparsed: sync reads it as
    /// untrusted input. `None` when the recipient has not responded to that
    /// version.
    fn fetch(&self, token: &str, version: i64, recipient_token: &str) -> Result<Option<Vec<u8>>>;
    fn put_manifest(&self, token: &str, manifest: &crate::documents::wire::Manifest) -> Result<()>;
}

pub trait AssetPublisher {
    fn publish(&self, token: &str, html: &[u8], pdf: &[u8]) -> Result<String>;
    /// Replace the published page, leaving every other object under the token
    /// alone.
    ///
    /// Void republishes a page saying so; the PDF beside it is the document the
    /// client was actually sent, and deleting it would break a link someone may
    /// have filed rather than answer it honestly.
    fn publish_page(&self, token: &str, html: &[u8]) -> Result<String>;

    /// The address every published object is served under — `public_base_url`.
    ///
    /// On the trait because a *recorded* address is only usable while this
    /// installation still serves it. After a bucket move the URL a page was
    /// published with names a host nobody is answering, and a page being written
    /// now must omit the image rather than point at it.
    fn public_base(&self) -> &str;

    /// Where these bytes are addressed once published.
    ///
    /// Content-addressed, so the same image always answers the same URL and a
    /// different one never collides with it — which is what makes a published
    /// object safe to treat as immutable. Pure, so a page can be rendered
    /// against this address before the object exists; that is what lets the
    /// upload wait until the render has succeeded.
    fn logo_url(&self, bytes: &[u8], mime: &str) -> String {
        crate::invoicing::r2::logo_public_url(self.public_base(), bytes, mime)
    }

    /// Put the letterhead logo beside the pages as its own object, answering
    /// [`AssetPublisher::logo_url`].
    ///
    /// **One object per distinct image**, not one per invoice: it is the
    /// operator's own mark, it carries no client data, and a mail client that
    /// refuses `data:` URIs — Gmail — fetches it once and caches it across every
    /// invoice. Whether to call it at all is the caller's decision:
    /// [`crate::invoicing::logo`] skips it when the object is already up there.
    ///
    /// Never a delete and never an overwrite of *different* bytes. Pages that
    /// have already been delivered point at these objects, and a delivered
    /// document may not change after delivery.
    fn publish_logo(&self, bytes: &[u8], mime: &str) -> Result<String>;
}

/// The two logo methods a fake publisher that simply succeeds needs, so the
/// dozen fakes across this crate do not each spell out the object layout — and
/// so a change to it lands in one place rather than fourteen.
#[cfg(test)]
macro_rules! fake_logo_publishing {
    ($base:expr) => {
        fn public_base(&self) -> &str {
            $base
        }
        fn publish_logo(&self, bytes: &[u8], mime: &str) -> $crate::error::Result<String> {
            Ok(self.logo_url(bytes, mime))
        }
    };
}
#[cfg(test)]
pub(crate) use fake_logo_publishing;

/// Why a client a best-effort step needs could not be built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnavailableState {
    /// None of its keys is set.
    NotConfigured,
    /// Some keys are set and these are not.
    Partial(Vec<&'static str>),
    /// Every key is set and the configuration was refused, for this reason.
    Refused(String),
}

/// A client that is not available, worded so a warning can say why and what
/// to do about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unavailable {
    /// The service, as a sentence names it: `Mailgun`, `R2`.
    pub service: &'static str,
    /// Every key the service needs.
    pub keys: &'static [&'static str],
    pub state: UnavailableState,
}

impl Unavailable {
    /// Whether the operator set any of the service's keys.
    pub fn is_configured(&self) -> bool {
        self.state != UnavailableState::NotConfigured
    }

    /// The clause saying why, e.g. `Mailgun is only partly configured
    /// (missing: mailgun_domain)`.
    pub fn why(&self) -> String {
        match &self.state {
            UnavailableState::NotConfigured => format!("{} is not configured", self.service),
            UnavailableState::Partial(missing) => format!(
                "{} is only partly configured (missing: {})",
                self.service,
                missing.join(", ")
            ),
            UnavailableState::Refused(reason) => {
                format!("the {} configuration was refused ({reason})", self.service)
            }
        }
    }

    /// The clause saying what to do, e.g. `set mailgun_domain`.
    pub fn fix(&self) -> String {
        match &self.state {
            UnavailableState::NotConfigured => format!("set {}", self.keys.join(", ")),
            UnavailableState::Partial(missing) => format!("set {}", missing.join(", ")),
            UnavailableState::Refused(_) => format!("correct the {} settings", self.service),
        }
    }
}

pub const INVOICE_ATTACHMENT: &str = "invoice.pdf";

#[derive(Debug, Clone, Copy)]
pub struct Attachment<'a> {
    pub filename: &'a str,
    pub content_type: &'a str,
    pub bytes: &'a [u8],
}

/// One message to a single recipient with any number of attachments, sent in
/// the order given.
///
/// `cc` entries are already formatted header values, so a name carrying a
/// comma is quoted before it gets here — `mailgun::format_address` is the one
/// place that happens, for a recipient as much as for the sender.
#[derive(Debug, Clone, Copy)]
pub struct OutgoingMail<'a> {
    pub to: &'a str,
    pub cc: &'a [String],
    pub subject: &'a str,
    pub text: &'a str,
    pub attachments: &'a [Attachment<'a>],
}

pub trait Mailer {
    fn send(&self, mail: &OutgoingMail<'_>) -> Result<()>;

    /// An invoice: the billing contact with every other contact copied and the
    /// PDF attached as [`INVOICE_ATTACHMENT`].
    fn send_invoice(
        &self,
        to: &str,
        cc: &[String],
        subject: &str,
        text: &str,
        pdf: &[u8],
    ) -> Result<()> {
        self.send(&OutgoingMail {
            to,
            cc,
            subject,
            text,
            attachments: &[Attachment {
                filename: INVOICE_ATTACHMENT,
                content_type: "application/pdf",
                bytes: pdf,
            }],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn send_invoice_is_send_with_the_invoice_attachment_name() {
        use std::cell::RefCell;
        struct Capture(RefCell<Option<(String, String)>>);
        impl Mailer for Capture {
            fn send(&self, mail: &OutgoingMail<'_>) -> Result<()> {
                let [a] = mail.attachments else {
                    panic!("one attachment, got {}", mail.attachments.len());
                };
                *self.0.borrow_mut() = Some((a.filename.to_string(), a.content_type.to_string()));
                Ok(())
            }
        }
        let m = Capture(RefCell::new(None));
        m.send_invoice("to@example.test", &[], "s", "t", b"%PDF-")
            .unwrap();
        assert_eq!(
            m.0.into_inner().unwrap(),
            ("invoice.pdf".into(), "application/pdf".into())
        );
    }

    struct Ok1;
    impl AssetPublisher for Ok1 {
        fn publish(&self, token: &str, _h: &[u8], _p: &[u8]) -> crate::error::Result<String> {
            Ok(format!("https://billing.example.com/i/{token}/index.html"))
        }
        fn publish_page(&self, token: &str, _h: &[u8]) -> crate::error::Result<String> {
            Ok(format!("https://billing.example.com/i/{token}/index.html"))
        }
        fake_logo_publishing!("https://billing.example.com/i");
    }

    #[test]
    fn publisher_trait_returns_url() {
        let url = Ok1.publish("tok", b"<html>", b"%PDF").unwrap();
        assert_eq!(url, "https://billing.example.com/i/tok/index.html");
    }

    #[test]
    fn publishing_a_page_answers_the_same_address_as_a_full_publish() {
        assert_eq!(
            Ok1.publish_page("tok", b"<html>").unwrap(),
            Ok1.publish("tok", b"<html>", b"%PDF").unwrap()
        );
    }
}
