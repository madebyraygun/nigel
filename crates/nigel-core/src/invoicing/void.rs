//! Void, and the teardown that follows it.
//!
//! [`crate::invoicing::invoices::void_invoice`] cancels an invoice in Nigel's
//! books. Two things it cannot reach outlive it: the Stripe payment link a
//! client was emailed, which stays chargeable, and the page published on R2,
//! which keeps offering the button that charges it. A payment taken through
//! either lands against an invoice `sync` no longer polls (`run_sync` selects
//! `sent`/`partial`/`overdue`), so it goes unrecorded — which is what this
//! module exists to prevent.
//!
//! **The teardown is best-effort, always.** The void is committed before either
//! call is made, and no failure out here rolls it back: Stripe being down is not
//! a reason for an invoice to stay open in the books. What a failure buys is a
//! sentence — the link's own URL, so an operator can kill it by hand.
//!
//! The whole matrix, per invoice:
//!
//! | Payment link on the row | `stripe_secret_key` | What void does |
//! |---|---|---|
//! | none | either | nothing, silently — there is no link to deactivate |
//! | present | configured | deactivates it; a failure warns and prints the URL |
//! | present | unset | warns and prints the URL — the link is live and chargeable whether or not this installation can reach Stripe |
//!
//! | Published | R2 + `public_base_url` | What void does |
//! |---|---|---|
//! | never published | either | nothing, silently — no page exists |
//! | published | configured | replaces index.html with the voided page; a failure warns. The PDF is left alone and the address keeps resolving |
//! | published | unset | warns: the page stays live saying the invoice is payable |
//!
//! So a void on an unpublished draft with no link — the ordinary case, and the
//! only one an unconfigured installation ever has — is silent, and every
//! sentence printed names something that is still live.

use rusqlite::Connection;

use crate::error::{NigelError, Result};
use crate::invoicing::cancellation::{Addressee, CancellationEmails, NotEmailed};
use crate::invoicing::client_emails::{
    invoice_voided_email, Composed, InvoiceVoidedEmail, PayLinkState,
};
use crate::invoicing::clients::get_client;
use crate::invoicing::email_templates::{load_or_built_in, EmailKind};
use crate::invoicing::gateway::{
    AssetPublisher, Mailer, OutgoingMail, PaidSession, PaymentGateway, Unavailable,
};
use crate::invoicing::invoices::{ensure_voidable, get_invoice, paid_amount, void_invoice};
use crate::invoicing::reminders::sent_from_nigel;
use crate::invoicing::render_html::voided_page_html;
use crate::invoicing::send::require_recipients;
use crate::invoicing::sent_to::{last_sent_to, SentRole, SentTo};
use crate::invoicing::sync::record_sessions;
use crate::models::Invoice;

/// What voiding a published invoice will do, said before it is done — the
/// confirmation dialog's caution and the note on a voided invoice's detail.
/// Deliberately conditional: which half runs depends on what is configured, and
/// the row itself does not record which of them did.
pub const PUBLISHED_VOID_NOTICE: &str =
    "This invoice was already published. Voiding it replaces the published page with a voided \
     notice and deactivates its Stripe payment link, wherever each of those is configured; \
     anything that is not configured stays live.";

/// What is still live after a void that could not replace the page.
pub const PUBLISHED_VOID_WARNING: &str =
    "Warning: this invoice was already published and the R2 publisher is not configured, so its \
     page stays live and still offers to take payment — take it down yourself.";

/// How one half of the teardown turned out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TeardownStep {
    /// Nothing to do: no payment link, or nothing was ever published.
    NotApplicable,
    /// There is something live, and the credentials to reach it are not
    /// configured.
    Skipped,
    Done,
    /// The upstream's own message, kept verbatim — `r2 403: SignatureDoesNotMatch`
    /// is the only information anyone has about why it refused.
    Failed(String),
}

impl TeardownStep {
    /// Is there something out there that a person still has to deal with?
    fn needs_a_human(&self) -> bool {
        matches!(self, Self::Skipped | Self::Failed(_))
    }
}

/// A void that happened, and what it managed to tear down.
#[derive(Debug, Clone)]
pub struct VoidOutcome {
    pub number: i64,
    pub link: TeardownStep,
    pub page: TeardownStep,
    /// The payment link that is still live, when one is. `None` when the link
    /// was deactivated, when there never was one, or when the row carries an id
    /// without a URL.
    pub payment_link_url: Option<String>,
}

impl VoidOutcome {
    /// The sentences every front end prints, in one place so the CLI, the TUI
    /// and the browser cannot say different things about the same void. Empty
    /// when nothing is left live, which is the ordinary case.
    pub fn warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        let at = match &self.payment_link_url {
            Some(url) => format!(": {url}"),
            None => String::new(),
        };
        match &self.link {
            TeardownStep::Skipped => out.push(format!(
                "Warning: stripe_secret_key is not configured, so the Stripe payment link is still \
                 live{at} — deactivate it in Stripe yourself."
            )),
            TeardownStep::Failed(message) => out.push(format!(
                "Warning: could not deactivate the Stripe payment link ({message}). It is still \
                 live{at} — deactivate it in Stripe yourself."
            )),
            TeardownStep::NotApplicable | TeardownStep::Done => {}
        }
        match &self.page {
            TeardownStep::Skipped => out.push(PUBLISHED_VOID_WARNING.to_string()),
            TeardownStep::Failed(message) => out.push(format!(
                "Warning: could not replace the published invoice page ({message}). It stays live \
                 and still offers to take payment — take it down yourself."
            )),
            TeardownStep::NotApplicable | TeardownStep::Done => {}
        }
        out
    }
}

/// Has this invoice put anything out in the world?
///
/// `false` means the teardown is a no-op whatever is configured — no link to
/// deactivate, no page to replace — and therefore that voiding it reaches no
/// network. A front end that has to freeze itself around a call it is going to
/// make asks this first, so an ordinary draft void stays the database write it
/// always was.
pub fn has_teardown_work(invoice: &Invoice) -> bool {
    invoice.stripe_payment_link_id.is_some() || invoice.published_at.is_some()
}

/// Void an invoice and take down what it published.
///
/// The order is the safe one: `void_invoice` runs first and commits, so a
/// refusal (already void, payments recorded) costs no network call, and neither
/// Stripe nor R2 can leave the books half-cancelled. `gateway` and `publisher`
/// are `Option` because void is the one invoicing command that works on an
/// installation with nothing configured — see the module's matrix.
pub fn void_invoice_with_teardown<G: PaymentGateway, P: AssetPublisher>(
    conn: &Connection,
    invoice_id: i64,
    today: &str,
    gateway: Option<&G>,
    publisher: Option<&P>,
) -> Result<VoidOutcome> {
    // Read before the write: `void_invoice` moves the status, and the teardown
    // works from the link and the token, which it does not touch.
    let invoice = get_invoice(conn, invoice_id)?;
    // The letterhead a send published, read back rather than rebuilt: void needs
    // no configuration and uploads nothing of its own, so the notice can only
    // point at an object that is known to be there — and only while this
    // installation still serves the address it was published to.
    let logo = publisher
        .map(|publisher| publisher.public_base())
        .and_then(|base| crate::invoicing::logo::published_logo_url(conn, base));
    void_invoice(conn, invoice_id, today)?;
    Ok(teardown(&invoice, logo.as_deref(), gateway, publisher))
}

/// Everything after the commit. Infallible by construction: each half reports
/// how it went, and neither can return an error that would read as a failed
/// void.
fn teardown<G: PaymentGateway, P: AssetPublisher>(
    invoice: &Invoice,
    logo_url: Option<&str>,
    gateway: Option<&G>,
    publisher: Option<&P>,
) -> VoidOutcome {
    let link = match (invoice.stripe_payment_link_id.as_deref(), gateway) {
        (None, _) => TeardownStep::NotApplicable,
        (Some(_), None) => TeardownStep::Skipped,
        (Some(id), Some(gateway)) => match gateway.deactivate_payment_link(id) {
            Ok(()) => TeardownStep::Done,
            Err(e) => TeardownStep::Failed(e.to_string()),
        },
    };

    let page = match (invoice.published_at.as_deref(), publisher) {
        (None, _) => TeardownStep::NotApplicable,
        (Some(_), None) => TeardownStep::Skipped,
        (Some(_), Some(publisher)) => {
            let html = voided_page_html(invoice.number, logo_url);
            match publisher.publish_page(&invoice.token, html.as_bytes()) {
                Ok(_) => TeardownStep::Done,
                Err(e) => TeardownStep::Failed(e.to_string()),
            }
        }
    };

    VoidOutcome {
        number: invoice.number,
        payment_link_url: match link.needs_a_human() {
            true => invoice.stripe_payment_link_url.clone(),
            false => None,
        },
        link,
        page,
    }
}

/// Who a void would email: the people the last send was recorded going to,
/// or, for an invoice sent before sends were recorded, the client's contacts
/// today, which are a guess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoidAudience {
    pub people: Vec<SentTo>,
    /// `false` when `people` is the client's contacts today rather than a
    /// record of the send.
    pub recorded: bool,
    /// Why nobody would be emailed, when `people` is empty.
    pub nobody: Option<&'static str>,
}

impl VoidAudience {
    /// Whether `people` is a guess the operator should check.
    pub fn guessed(&self) -> bool {
        !self.recorded && !self.people.is_empty()
    }

    pub fn addressees(&self) -> Vec<Addressee> {
        self.people.iter().map(addressee).collect()
    }
}

/// What the confirmation says over a guessed audience.
pub const GUESSED_AUDIENCE_NOTICE: &str =
    "Nigel has no record of who this invoice was emailed to, because it was sent before Nigel \
     kept one. These are the client's contacts today: check them before you confirm, or skip \
     the email.";

fn addressee(person: &SentTo) -> Addressee {
    Addressee {
        role: match person.role {
            SentRole::To => "to",
            SentRole::Cc => "cc",
        },
        name: person.name.clone(),
        email: person.email.clone(),
    }
}

/// Who voiding `invoice` would email. An invoice that was never sent emails
/// nobody, and so does one Nigel did not send itself, such as an imported
/// one, and one whose client has no address left to guess from.
pub fn void_audience(conn: &Connection, invoice: &Invoice) -> Result<VoidAudience> {
    let nobody = |why: &'static str| VoidAudience {
        people: Vec::new(),
        recorded: true,
        nobody: Some(why),
    };
    if invoice.published_at.is_none() {
        return Ok(nobody("it was never sent"));
    }
    if !sent_from_nigel(invoice) {
        return Ok(nobody("it was not sent from Nigel"));
    }
    let recorded = last_sent_to(conn, invoice.id)?;
    if !recorded.is_empty() {
        return Ok(VoidAudience {
            people: recorded,
            recorded: true,
            nobody: None,
        });
    }
    let client = get_client(conn, invoice.client_id)?;
    match require_recipients(conn, &client) {
        Ok(recipients) => Ok(VoidAudience {
            people: recipients.people,
            recorded: false,
            nobody: None,
        }),
        Err(NigelError::Conflict { .. }) => Ok(nobody("the client has no email address")),
        Err(e) => Err(e),
    }
}

/// Refuse to email a guessed audience nobody has looked at: a void run with
/// `--yes`, or an API call that did not say to email. Nothing is voided.
/// `how` names what to do instead, in the caller's own terms.
pub fn refuse_unseen_guess(invoice: &Invoice, audience: &VoidAudience, how: &str) -> Result<()> {
    if !audience.guessed() {
        return Ok(());
    }
    let list = audience
        .people
        .iter()
        .map(SentTo::address)
        .collect::<Vec<_>>()
        .join(", ");
    Err(NigelError::Conflict {
        code: "void_audience_guessed",
        message: format!(
            "Invoice #{} was not voided and nobody was emailed: Nigel has no record of who it was sent to, and the client's contacts today ({list}) are only a guess. {how}",
            invoice.number
        ),
    })
}

/// Whether Stripe was checked for a payment against the invoice before the
/// void.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaymentCheck {
    /// The invoice has no payment link, so there is nothing to check.
    NotNeeded,
    /// Stripe has no payment against it.
    Clear,
    /// Stripe could not be asked, for this reason.
    Unchecked(String),
}

impl PaymentCheck {
    /// Whether the email may say that nothing is owed.
    pub fn checked(&self) -> bool {
        !matches!(self, PaymentCheck::Unchecked(_))
    }

    /// What a confirmation says before a void whose payments could not be
    /// checked; `None` when they were.
    pub fn caution(&self) -> Option<String> {
        match self {
            PaymentCheck::Unchecked(why) => Some(format!(
                "Stripe could not be checked for a payment against this invoice ({why}). If the client has already paid, voiding it leaves that payment unrecorded, and the email will not say that nothing is owed."
            )),
            _ => None,
        }
    }
}

/// What a confirmation says when the saved voided email cannot say that
/// Stripe could not be checked.
pub fn owed_caution(conn: &Connection) -> Option<String> {
    crate::invoicing::cancellation::missing_placeholder_caution(
        &crate::invoicing::cancellation::templates_without(
            conn,
            &[EmailKind::InvoiceVoided],
            "owedStatus",
        ),
        "owedStatus",
        "it cannot tell the client that the payment could not be checked",
    )
}

/// Ask Stripe for payments against `invoice` and record any that `sync` has
/// not, so a paid invoice is never voided. Run as close to the void as the
/// caller can: a payment found refuses it, recorded, with `after_payment`
/// run on the invoice as it now stands so the page and the operator's notice
/// follow the payment as they do after a sync. A payment still processing
/// refuses too, since it would settle against a void invoice. Stripe that
/// cannot be asked is not a refusal: the void may be urgent, so the answer
/// says so instead. A payment Stripe has that cannot be recorded is.
pub fn check_payments<G: PaymentGateway>(
    conn: &Connection,
    invoice: &Invoice,
    today: &str,
    gateway: Option<&G>,
    after_payment: impl FnOnce(&Invoice) -> Vec<String>,
) -> Result<PaymentCheck> {
    let invoice = get_invoice(conn, invoice.id)?;
    ensure_voidable(conn, &invoice)?;
    let Some(link_id) = invoice.stripe_payment_link_id.as_deref() else {
        return Ok(PaymentCheck::NotNeeded);
    };
    let Some(gateway) = gateway else {
        return Ok(PaymentCheck::Unchecked(
            "stripe_secret_key is not configured".into(),
        ));
    };
    let sessions = match gateway.checkout_sessions(link_id) {
        Ok(sessions) => sessions,
        Err(e) => return Ok(PaymentCheck::Unchecked(e.to_string())),
    };
    let recorded = match record_all_or_none(conn, invoice.id, &sessions.paid, today) {
        Ok(recorded) => recorded,
        Err(e) => {
            // Another run recording the same payment first is the usual
            // cause, and then the payment is in the books after all.
            ensure_voidable(conn, &get_invoice(conn, invoice.id)?)?;
            return Err(NigelError::Other(format!(
                "Invoice #{} was not voided: Stripe has a payment against it that could not be recorded ({e}). Try again.",
                invoice.number
            )));
        }
    };
    if recorded > 0 {
        let now = get_invoice(conn, invoice.id)?;
        let mut message = format!(
            "Invoice #{} was not voided: Stripe has a payment of {:.2} against it that had not been synced, which is now recorded. An invoice with payments cannot be voided.",
            invoice.number,
            paid_amount(conn, invoice.id)?
        );
        for line in after_payment(&now) {
            message.push('\n');
            message.push_str(&line);
        }
        return Err(NigelError::Conflict {
            code: "has_payments",
            message,
        });
    }
    ensure_voidable(conn, &invoice)?;
    if sessions.processing.is_empty() {
        if let Some(id) = sessions.unreadable.first() {
            return Ok(PaymentCheck::Unchecked(format!(
                "Stripe did not say how the bank payment on checkout session {id} stands"
            )));
        }
    } else {
        let amount: f64 = sessions.processing.iter().map(|s| s.amount).sum();
        return Err(NigelError::Conflict {
            code: "payment_processing",
            message: format!(
                "Invoice #{} was not voided: a payment of {amount:.2} through Stripe is still processing, as a bank transfer can for several days. Run `nigel invoice sync` once it settles; if it fails instead, void the invoice then.",
                invoice.number
            ),
        });
    }
    Ok(PaymentCheck::Clear)
}

/// Record every paid session or none, so a refusal never leaves part of what
/// Stripe has in the books without the follow-up a recorded payment gets.
fn record_all_or_none(
    conn: &Connection,
    invoice_id: i64,
    sessions: &[PaidSession],
    today: &str,
) -> Result<u32> {
    // Taking the write lock first makes a concurrent check wait its turn and
    // then find the payment recorded, rather than fail on the upgrade.
    let (begin, commit, rollback) = match conn.is_autocommit() {
        true => ("BEGIN IMMEDIATE", "COMMIT", "ROLLBACK"),
        false => (
            "SAVEPOINT void_payments",
            "RELEASE void_payments",
            "ROLLBACK TO void_payments; RELEASE void_payments",
        ),
    };
    if sessions.is_empty() {
        return Ok(0);
    }
    conn.execute_batch(begin)?;
    match record_sessions(conn, invoice_id, sessions, today) {
        Ok(recorded) => {
            conn.execute_batch(commit)?;
            Ok(recorded)
        }
        Err(e) => {
            // SQLite may already have rolled back on a hard failure; the
            // failure is what to report either way.
            if !conn.is_autocommit() {
                let _ = conn.execute_batch(rollback);
            }
            Err(e)
        }
    }
}

/// What the voided email may say about the payment link, from what the
/// teardown managed.
pub fn pay_link_state(outcome: &VoidOutcome) -> PayLinkState {
    if outcome.link == TeardownStep::Done {
        PayLinkState::Off
    } else if outcome.link.needs_a_human() || outcome.page.needs_a_human() {
        PayLinkState::StillLive
    } else {
        PayLinkState::None
    }
}

/// What the voided email says beyond the template.
pub struct VoidWords<'a> {
    pub company: &'a str,
    /// From [`crate::invoicing::cancellation::Opening::as_greeting`].
    pub greeting: Option<&'a str>,
    pub note: Option<&'a str>,
    /// From [`PaymentCheck::checked`].
    pub payments_checked: bool,
}

/// Email `audience` that `invoice`, voided with `outcome`, is cancelled: one
/// message, the To first and everyone else copied, as the send went. `invoice`
/// is the row as it was before the void.
pub fn notify_void<M: Mailer>(
    conn: &Connection,
    invoice: &Invoice,
    outcome: &VoidOutcome,
    audience: &VoidAudience,
    words: &VoidWords<'_>,
    mailer: std::result::Result<&M, &Unavailable>,
) -> CancellationEmails {
    let who = audience.addressees();
    if who.is_empty() {
        return CancellationEmails::default();
    }
    let mailer = match mailer {
        Ok(mailer) => mailer,
        Err(unavailable) => return CancellationEmails::unavailable(who, unavailable),
    };
    let client_name = match get_client(conn, invoice.client_id) {
        Ok(client) => client.name,
        Err(e) => {
            return CancellationEmails::none_sent(
                who,
                &format!("the client could not be loaded: {e}"),
            )
        }
    };
    let (sign_off, sign_off_error) = match crate::invoicing::greeting::saved_sign_off(conn) {
        Ok(sign_off) => (sign_off, None),
        Err(e) => (None, Some(e)),
    };
    let (template, template_error) = load_or_built_in(conn, EmailKind::InvoiceVoided);
    let to = &audience.people[0];
    let Composed {
        subject,
        body,
        note,
    } = invoice_voided_email(
        &template,
        &InvoiceVoidedEmail {
            invoice,
            company: words.company,
            client_name: &client_name,
            recipient_name: to.name.as_deref(),
            sent_on: invoice.published_at.as_deref().unwrap_or_default(),
            pay_link: pay_link_state(outcome),
            payments_checked: words.payments_checked,
            greeting: words.greeting,
            sign_off: sign_off.as_deref(),
            note: words.note,
        },
    );
    let cc: Vec<String> = audience.people[1..].iter().map(SentTo::address).collect();
    match mailer.send(&OutgoingMail {
        to: &to.address(),
        cc: &cc,
        subject: &subject,
        text: &body,
        attachments: &[],
    }) {
        Ok(()) => {
            let mut notes: Vec<String> = note.into_iter().collect();
            if let Some(e) = sign_off_error {
                notes.push(format!(
                    "Warning: the voided email went without the email sign-off ({e})."
                ));
            }
            if let Some(e) = template_error {
                notes.push(format!(
                    "Warning: the voided email went in the built-in wording ({e})."
                ));
            }
            CancellationEmails {
                emailed: who,
                notes,
                ..CancellationEmails::default()
            }
        }
        Err(e) => CancellationEmails {
            not_emailed: who
                .into_iter()
                .map(|addressee| NotEmailed::failed(addressee, &e))
                .collect(),
            ..CancellationEmails::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{get_connection, init_db};
    use crate::error::NigelError;
    use crate::invoicing::clients::add_client;
    use crate::invoicing::gateway::{CheckoutSessions, PaidSession, PaymentLink};
    use crate::invoicing::invoices::{
        create_invoice, mark_published, record_payment, set_payment_link, NewLineItem,
    };
    use crate::migrations::run_migrations;
    use crate::models::Client;
    use std::cell::RefCell;

    fn test_conn() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let conn = get_connection(&dir.path().join("t.db")).unwrap();
        init_db(&conn).unwrap();
        run_migrations(&conn).unwrap();
        (dir, conn)
    }

    fn seed(conn: &Connection) -> i64 {
        let cid = add_client(conn, "Acme", Some("a@b.test"), None, None).unwrap();
        let items = vec![NewLineItem {
            description: "W".into(),
            quantity: 1.0,
            unit_amount: 100.0,
        }];
        create_invoice(conn, cid, "2026-08-04", None, "USD", &items, None, None).unwrap()
    }

    /// A sent invoice: a payment link a client can still use, and a page.
    fn seed_sent(conn: &Connection) -> i64 {
        let id = seed(conn);
        set_payment_link(conn, id, "plink_1", "https://buy.stripe.com/x").unwrap();
        mark_published(conn, id, "2026-08-04").unwrap();
        id
    }

    #[derive(Default)]
    struct FakeGw {
        deactivated: RefCell<Vec<String>>,
    }
    impl PaymentGateway for FakeGw {
        fn create_payment_link(&self, _i: &Invoice, _c: &Client) -> Result<PaymentLink> {
            unreachable!("void creates nothing")
        }
        fn paid_sessions(&self, _id: &str) -> Result<Vec<PaidSession>> {
            Ok(vec![])
        }
        fn deactivate_payment_link(&self, id: &str) -> Result<()> {
            self.deactivated.borrow_mut().push(id.to_string());
            Ok(())
        }
    }

    /// Stripe answering the way it does when the key is wrong.
    struct FailGw;
    impl PaymentGateway for FailGw {
        fn create_payment_link(&self, _i: &Invoice, _c: &Client) -> Result<PaymentLink> {
            unreachable!("void creates nothing")
        }
        fn paid_sessions(&self, _id: &str) -> Result<Vec<PaidSession>> {
            Ok(vec![])
        }
        fn deactivate_payment_link(&self, _id: &str) -> Result<()> {
            Err(NigelError::Other(
                "stripe 401: Invalid API Key provided".into(),
            ))
        }
    }

    #[derive(Default)]
    struct FakePub {
        pages: RefCell<Vec<(String, String)>>,
        full_publishes: RefCell<u32>,
    }
    impl AssetPublisher for FakePub {
        fn publish(&self, token: &str, _h: &[u8], _p: &[u8]) -> Result<String> {
            *self.full_publishes.borrow_mut() += 1;
            Ok(format!("https://billing.example.test/i/{token}/index.html"))
        }
        fn publish_page(&self, token: &str, html: &[u8]) -> Result<String> {
            self.pages
                .borrow_mut()
                .push((token.to_string(), String::from_utf8(html.to_vec()).unwrap()));
            Ok(format!("https://billing.example.test/i/{token}/index.html"))
        }
        fn public_base(&self) -> &str {
            "https://billing.example.test/i"
        }
        fn publish_logo(&self, _bytes: &[u8], _mime: &str) -> Result<String> {
            unreachable!("void publishes no logo; it points at the one a send left")
        }
    }

    struct ForbiddenPub;
    impl AssetPublisher for ForbiddenPub {
        fn publish(&self, _t: &str, _h: &[u8], _p: &[u8]) -> Result<String> {
            unreachable!("void publishes no PDF")
        }
        fn publish_page(&self, _t: &str, _h: &[u8]) -> Result<String> {
            Err(NigelError::Other(
                "r2 403: <Error><Code>SignatureDoesNotMatch</Code></Error>".into(),
            ))
        }
        fn public_base(&self) -> &str {
            "https://billing.example.test/i"
        }
        fn publish_logo(&self, _bytes: &[u8], _mime: &str) -> Result<String> {
            unreachable!("void publishes no logo; it points at the one a send left")
        }
    }

    /// A fully configured installation: the link goes inactive and the page is
    /// replaced with one that says so.
    #[test]
    fn voiding_a_sent_invoice_deactivates_the_link_and_republishes_the_page() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        let token = get_invoice(&conn, id).unwrap().token;
        let gateway = FakeGw::default();
        let publisher = FakePub::default();

        let outcome =
            void_invoice_with_teardown(&conn, id, "2026-08-06", Some(&gateway), Some(&publisher))
                .expect("voids");

        assert_eq!(outcome.link, TeardownStep::Done);
        assert_eq!(outcome.page, TeardownStep::Done);
        assert_eq!(outcome.payment_link_url, None);
        assert!(outcome.warnings().is_empty(), "{:?}", outcome.warnings());
        assert_eq!(*gateway.deactivated.borrow(), vec!["plink_1".to_string()]);

        let pages = publisher.pages.borrow();
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].0, token);
        assert!(pages[0].1.contains("voided"), "got: {}", pages[0].1);
        assert!(pages[0].1.contains("#1248"), "got: {}", pages[0].1);
        // The PDF the client was sent is left where it is.
        assert_eq!(*publisher.full_publishes.borrow(), 0);

        assert_eq!(get_invoice(&conn, id).unwrap().status, "void");
    }

    /// TASK-105 AC-5. A void replaces the page; the letterhead survives it. The
    /// notice is still the operator's page, and the logo object it points at is
    /// the one their last send put there — nothing here uploads or deletes it.
    #[test]
    fn a_voids_republished_page_keeps_the_letterhead_logo() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        record_published_logo(&conn, "https://billing.example.test/i/logo-1a2b3c4d.png");
        let gateway = FakeGw::default();
        let publisher = FakePub::default();

        void_invoice_with_teardown(&conn, id, "2026-08-06", Some(&gateway), Some(&publisher))
            .expect("voids");

        let pages = publisher.pages.borrow();
        assert!(
            pages[0]
                .1
                .contains("<img src=\"https://billing.example.test/i/logo-1a2b3c4d.png\""),
            "got: {}",
            pages[0].1
        );
        assert!(pages[0].1.contains("voided"), "got: {}", pages[0].1);
    }

    /// The record a send leaves behind: the fingerprint and the address.
    fn record_published_logo(conn: &Connection, url: &str) {
        crate::db::set_metadata(
            conn,
            crate::invoicing::logo::PUBLISHED_LOGO_KEY,
            &format!("deadbeef {url}"),
        )
        .unwrap();
    }

    /// **A bucket move must not put a decommissioned domain on a page.** The
    /// recorded address belongs to a host this installation no longer serves, so
    /// the notice omits the image rather than pointing at it.
    #[test]
    fn a_void_after_a_bucket_move_omits_the_logo() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        record_published_logo(&conn, "https://old-bucket.example.test/i/logo-1a2b3c4d.png");
        let publisher = FakePub::default();

        void_invoice_with_teardown(
            &conn,
            id,
            "2026-08-06",
            Some(&FakeGw::default()),
            Some(&publisher),
        )
        .expect("voids");

        let pages = publisher.pages.borrow();
        assert!(
            !pages[0].1.contains("<img"),
            "the old bucket is not this installation's to link to: {}",
            pages[0].1
        );
        assert!(pages[0].1.contains("voided"), "the notice still stands");
    }

    /// **Clearing the logo clears the record**, so the next document published
    /// carries none — while the objects behind already-delivered pages stay put.
    #[test]
    fn a_void_after_the_logo_was_cleared_carries_none() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        record_published_logo(&conn, "https://billing.example.test/i/logo-1a2b3c4d.png");
        crate::invoicing::logo::set_company_logo(&conn, "").unwrap();
        let publisher = FakePub::default();

        void_invoice_with_teardown(
            &conn,
            id,
            "2026-08-06",
            Some(&FakeGw::default()),
            Some(&publisher),
        )
        .expect("voids");

        assert!(!publisher.pages.borrow()[0].1.contains("<img"));
    }

    /// An installation that never published a logo gets a notice with no image
    /// rather than one pointing at an object that is not there.
    #[test]
    fn a_void_with_no_published_logo_writes_a_page_with_no_image() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        let publisher = FakePub::default();

        void_invoice_with_teardown(
            &conn,
            id,
            "2026-08-06",
            Some(&FakeGw::default()),
            Some(&publisher),
        )
        .expect("voids");

        assert!(!publisher.pages.borrow()[0].1.contains("<img"));
    }

    /// AC #2: the void stands, and the URL is handed over for manual cleanup.
    #[test]
    fn a_stripe_failure_leaves_the_invoice_voided_and_names_the_link() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        let publisher = FakePub::default();

        let outcome =
            void_invoice_with_teardown(&conn, id, "2026-08-06", Some(&FailGw), Some(&publisher))
                .expect("the void is not rolled back");

        assert_eq!(get_invoice(&conn, id).unwrap().status, "void");
        assert!(matches!(outcome.link, TeardownStep::Failed(_)));
        assert_eq!(
            outcome.payment_link_url.as_deref(),
            Some("https://buy.stripe.com/x")
        );
        let warnings = outcome.warnings().join("\n");
        assert!(warnings.contains("https://buy.stripe.com/x"), "{warnings}");
        assert!(warnings.contains("Invalid API Key provided"), "{warnings}");
        // The other half still ran: one failure does not cancel the other.
        assert_eq!(outcome.page, TeardownStep::Done);
    }

    #[test]
    fn a_publish_failure_leaves_the_invoice_voided_and_says_the_page_is_live() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        let gateway = FakeGw::default();

        let outcome = void_invoice_with_teardown(
            &conn,
            id,
            "2026-08-06",
            Some(&gateway),
            Some(&ForbiddenPub),
        )
        .expect("the void is not rolled back");

        assert_eq!(get_invoice(&conn, id).unwrap().status, "void");
        assert_eq!(outcome.link, TeardownStep::Done);
        assert!(matches!(outcome.page, TeardownStep::Failed(_)));
        let warnings = outcome.warnings().join("\n");
        assert!(warnings.contains("SignatureDoesNotMatch"), "{warnings}");
        // Nothing about Stripe: that link is off.
        assert!(!warnings.contains("Stripe"), "{warnings}");
    }

    /// The predicate a front end freezes itself on has to agree with what the
    /// teardown actually does, or a screen promises calls that never happen.
    #[test]
    fn nothing_to_tear_down_means_both_halves_are_not_applicable() {
        let (_d, conn) = test_conn();
        let draft = get_invoice(&conn, seed(&conn)).unwrap();
        assert!(!has_teardown_work(&draft));
        let outcome = teardown(
            &draft,
            None,
            Some(&FakeGw::default()),
            Some(&FakePub::default()),
        );
        assert_eq!(outcome.link, TeardownStep::NotApplicable);
        assert_eq!(outcome.page, TeardownStep::NotApplicable);

        let (_d2, other) = test_conn();
        let sent = get_invoice(&other, seed_sent(&other)).unwrap();
        assert!(has_teardown_work(&sent));
    }

    /// A link with no page, and a page with no link, are each work.
    #[test]
    fn either_half_alone_is_teardown_work() {
        let (_d, conn) = test_conn();
        let linked = seed(&conn);
        set_payment_link(&conn, linked, "plink_1", "https://buy.stripe.com/x").unwrap();
        assert!(has_teardown_work(&get_invoice(&conn, linked).unwrap()));

        let (_d2, other) = test_conn();
        let published = seed(&other);
        mark_published(&other, published, "2026-08-04").unwrap();
        assert!(has_teardown_work(&get_invoice(&other, published).unwrap()));
    }

    /// The ordinary void on an installation with nothing configured: an
    /// unpublished draft has nothing live, so it says nothing.
    #[test]
    fn voiding_an_unpublished_draft_with_no_config_is_silent() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);

        let outcome =
            void_invoice_with_teardown(&conn, id, "2026-08-06", None::<&FakeGw>, None::<&FakePub>)
                .expect("voids");

        assert_eq!(outcome.link, TeardownStep::NotApplicable);
        assert_eq!(outcome.page, TeardownStep::NotApplicable);
        assert!(outcome.warnings().is_empty(), "{:?}", outcome.warnings());
        assert_eq!(get_invoice(&conn, id).unwrap().status, "void");
    }

    /// Unconfigured, but something is live: both halves say what is still out
    /// there, and the link warning carries the URL.
    #[test]
    fn voiding_a_published_invoice_with_no_config_warns_about_both() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);

        let outcome =
            void_invoice_with_teardown(&conn, id, "2026-08-06", None::<&FakeGw>, None::<&FakePub>)
                .expect("voids");

        assert_eq!(outcome.link, TeardownStep::Skipped);
        assert_eq!(outcome.page, TeardownStep::Skipped);
        assert_eq!(
            outcome.payment_link_url.as_deref(),
            Some("https://buy.stripe.com/x")
        );
        let warnings = outcome.warnings();
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].contains("stripe_secret_key"), "{warnings:?}");
        assert!(
            warnings[0].contains("https://buy.stripe.com/x"),
            "{warnings:?}"
        );
        assert_eq!(warnings[1], PUBLISHED_VOID_WARNING);
    }

    /// A send that failed after the link was created leaves a draft carrying a
    /// live link. Nothing was published, so only the link half has anything to
    /// say.
    #[test]
    fn an_unpublished_invoice_that_has_a_link_still_gets_it_deactivated() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        set_payment_link(&conn, id, "plink_1", "https://buy.stripe.com/x").unwrap();
        let gateway = FakeGw::default();
        let publisher = FakePub::default();

        let outcome =
            void_invoice_with_teardown(&conn, id, "2026-08-06", Some(&gateway), Some(&publisher))
                .expect("voids");

        assert_eq!(outcome.link, TeardownStep::Done);
        assert_eq!(outcome.page, TeardownStep::NotApplicable);
        assert!(publisher.pages.borrow().is_empty(), "nothing to replace");
        assert!(outcome.warnings().is_empty());
    }

    /// The guard runs before anything leaves the machine, so a refused void
    /// cannot deactivate a link on an invoice that is still open.
    #[test]
    fn a_refused_void_makes_no_call_and_leaves_the_invoice_alone() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        record_payment(&conn, id, 100.0, "2026-08-05", "stripe", None, "2026-08-05").unwrap();
        let gateway = FakeGw::default();
        let publisher = FakePub::default();

        let err =
            void_invoice_with_teardown(&conn, id, "2026-08-06", Some(&gateway), Some(&publisher))
                .unwrap_err();

        assert!(
            matches!(
                err,
                NigelError::Conflict {
                    code: "has_payments",
                    ..
                }
            ),
            "got: {err:?}"
        );
        assert!(gateway.deactivated.borrow().is_empty());
        assert!(publisher.pages.borrow().is_empty());
        assert_ne!(get_invoice(&conn, id).unwrap().status, "void");
    }

    #[test]
    fn voiding_an_already_void_invoice_is_still_refused() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        let gateway = FakeGw::default();
        let publisher = FakePub::default();
        void_invoice_with_teardown(&conn, id, "2026-08-06", Some(&gateway), Some(&publisher))
            .expect("voids once");

        let err =
            void_invoice_with_teardown(&conn, id, "2026-08-07", Some(&gateway), Some(&publisher))
                .unwrap_err();

        assert!(
            matches!(
                err,
                NigelError::Conflict {
                    code: "already_void",
                    ..
                }
            ),
            "got: {err:?}"
        );
        // And the second attempt did not deactivate the link a second time.
        assert_eq!(gateway.deactivated.borrow().len(), 1);
    }

    /// The reason the teardown exists, from the other end: an invoice that was
    /// sent and never paid, then voided, is no longer polled — so a payment
    /// taken through a link that was *not* deactivated would go unrecorded.
    /// `sync` skips it on status alone, and the row keeps its link id, so the
    /// teardown is the only thing standing between the two.
    #[test]
    fn sync_records_nothing_against_an_invoice_voided_after_it_was_sent() {
        use crate::invoicing::invoices::paid_amount;
        use crate::invoicing::sync::sync_all_report;

        struct PayingGw;
        impl PaymentGateway for PayingGw {
            fn create_payment_link(&self, _i: &Invoice, _c: &Client) -> Result<PaymentLink> {
                unreachable!()
            }
            fn paid_sessions(&self, id: &str) -> Result<Vec<PaidSession>> {
                Ok(vec![PaidSession {
                    session_id: format!("cs_{id}"),
                    amount: 100.0,
                    paid_at: None,
                }])
            }
            fn deactivate_payment_link(&self, _id: &str) -> Result<()> {
                Ok(())
            }
        }

        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        assert_eq!(get_invoice(&conn, id).unwrap().status, "sent");

        let publisher = FakePub::default();
        void_invoice_with_teardown(&conn, id, "2026-08-06", Some(&PayingGw), Some(&publisher))
            .expect("voids");

        let report =
            sync_all_report(&conn, "2026-08-07", &PayingGw).expect("a run with nothing in it");
        assert_eq!(report.invoices_checked, 0, "a void invoice is not polled");
        assert_eq!(report.recorded, 0);
        assert_eq!(paid_amount(&conn, id).unwrap(), 0.0);
        // The id is still on the row — being skipped is a fact about the status,
        // not about the link having been forgotten.
        assert_eq!(
            get_invoice(&conn, id)
                .unwrap()
                .stripe_payment_link_id
                .as_deref(),
            Some("plink_1")
        );
    }

    /// To, CCs, subject and body of one message.
    type Sent = (String, Vec<String>, String, String);

    /// Records each message; refuses every one when `fail` is set.
    #[derive(Default)]
    struct FakeMail {
        sent: RefCell<Vec<Sent>>,
        fail: bool,
    }
    impl Mailer for FakeMail {
        fn send(&self, mail: &OutgoingMail<'_>) -> Result<()> {
            if self.fail {
                return Err(NigelError::Other("mailgun 500: boom".into()));
            }
            self.sent.borrow_mut().push((
                mail.to.to_string(),
                mail.cc.to_vec(),
                mail.subject.to_string(),
                mail.text.to_string(),
            ));
            Ok(())
        }
    }

    fn sent_to_pat_and_ops(conn: &Connection, id: i64) {
        crate::invoicing::sent_to::record_sent_to(
            conn,
            id,
            "2026-08-04",
            &[
                SentTo {
                    role: SentRole::To,
                    name: Some("Pat Example".into()),
                    email: "pat@acme.test".into(),
                },
                SentTo {
                    role: SentRole::Cc,
                    name: None,
                    email: "ops@acme.test".into(),
                },
            ],
        )
        .unwrap();
    }

    fn words(note: Option<&str>, payments_checked: bool) -> VoidWords<'_> {
        VoidWords {
            company: "Initech",
            greeting: None,
            note,
            payments_checked,
        }
    }

    /// Check Stripe, void `id` with `gateway`, then email whoever it was sent
    /// to, as every front end does.
    fn void_and_notify<G: PaymentGateway, M: Mailer>(
        conn: &Connection,
        id: i64,
        gateway: Option<&G>,
        mail: &M,
    ) -> CancellationEmails {
        let before = get_invoice(conn, id).unwrap();
        let audience = void_audience(conn, &before).unwrap();
        let payments =
            check_payments(conn, &before, "2026-08-06", gateway, |_| Vec::new()).unwrap();
        let outcome =
            void_invoice_with_teardown(conn, id, "2026-08-06", gateway, Some(&FakePub::default()))
                .unwrap();
        notify_void(
            conn,
            &before,
            &outcome,
            &audience,
            &words(Some("A corrected invoice will follow."), payments.checked()),
            Ok(mail),
        )
    }

    /// A Stripe holding one paid session for every link.
    struct PaidGw;
    impl PaymentGateway for PaidGw {
        fn create_payment_link(&self, _i: &Invoice, _c: &Client) -> Result<PaymentLink> {
            unreachable!()
        }
        fn paid_sessions(&self, _id: &str) -> Result<Vec<PaidSession>> {
            Ok(vec![PaidSession {
                session_id: "cs_1".into(),
                amount: 100.0,
                paid_at: None,
            }])
        }
        fn deactivate_payment_link(&self, _id: &str) -> Result<()> {
            Ok(())
        }
    }

    /// A Stripe that cannot be reached.
    struct DownGw;
    impl PaymentGateway for DownGw {
        fn create_payment_link(&self, _i: &Invoice, _c: &Client) -> Result<PaymentLink> {
            unreachable!()
        }
        fn paid_sessions(&self, _id: &str) -> Result<Vec<PaidSession>> {
            Err(NigelError::Other("stripe request: timed out".into()))
        }
        fn deactivate_payment_link(&self, _id: &str) -> Result<()> {
            Err(NigelError::Other("stripe request: timed out".into()))
        }
    }

    #[test]
    fn a_void_emails_whoever_the_send_went_to_and_says_the_link_is_off() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        sent_to_pat_and_ops(&conn, id);
        let mail = FakeMail::default();
        let report = void_and_notify(&conn, id, Some(&FakeGw::default()), &mail);

        assert_eq!(
            report
                .emailed
                .iter()
                .map(Addressee::address)
                .collect::<Vec<_>>(),
            ["Pat Example <pat@acme.test>", "ops@acme.test"]
        );
        let sent = mail.sent.borrow();
        assert_eq!(sent.len(), 1, "one message, as the send went");
        let (to, cc, subject, text) = &sent[0];
        assert_eq!(to, "Pat Example <pat@acme.test>");
        assert_eq!(cc, &["ops@acme.test".to_string()]);
        assert_eq!(subject, "Cancelled: invoice #1248 from Initech");
        assert!(text.starts_with("Hello Pat Example,\n\nInvoice #1248 for $100.00, sent on August 4, 2026, has been cancelled. Nothing is owed on it.\n\nThe payment link has been turned off.\n\nA corrected invoice will follow."), "{text}");
        assert_eq!(get_invoice(&conn, id).unwrap().status, "void");
    }

    #[test]
    fn the_email_opens_plainly_rather_than_with_the_message_the_invoice_was_sent_with() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        sent_to_pat_and_ops(&conn, id);
        crate::invoicing::invoices::set_email_greeting(
            &conn,
            id,
            Some("Hi ${firstName},\n\nHere is your invoice for November; please pay using the link below."),
        )
        .unwrap();
        let mail = FakeMail::default();
        void_and_notify(&conn, id, Some(&FakeGw::default()), &mail);
        let text = &mail.sent.borrow()[0].3;
        assert!(
            text.starts_with("Hello Pat Example,\n\nInvoice #1248"),
            "{text}"
        );
        assert!(!text.contains("please pay"), "{text}");
    }

    #[test]
    fn a_link_that_could_not_be_turned_off_is_never_claimed_off() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        sent_to_pat_and_ops(&conn, id);
        let mail = FakeMail::default();
        void_and_notify(&conn, id, Some(&FailGw), &mail);
        let text = &mail.sent.borrow()[0].3;
        assert!(!text.contains("turned off"), "{text}");
        assert!(
            text.contains("Please don't pay through the link in the earlier email."),
            "{text}"
        );
    }

    #[test]
    fn a_payment_stripe_has_and_sync_had_not_refuses_the_void_and_is_recorded() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        sent_to_pat_and_ops(&conn, id);
        let followed = std::cell::RefCell::new(Vec::new());
        let err = check_payments(
            &conn,
            &get_invoice(&conn, id).unwrap(),
            "2026-08-06",
            Some(&PaidGw),
            |paid| {
                followed.borrow_mut().push(paid.status.clone());
                vec!["Warning: the page could not be republished.".into()]
            },
        )
        .unwrap_err();
        assert!(
            matches!(
                err,
                NigelError::Conflict {
                    code: "has_payments",
                    ..
                }
            ),
            "{err:?}"
        );
        let said = err.to_string();
        assert!(said.contains("Stripe has a payment of 100.00"), "{said}");
        assert!(
            said.ends_with("\nWarning: the page could not be republished."),
            "{said}"
        );
        assert_eq!(paid_amount(&conn, id).unwrap(), 100.0);
        assert_eq!(
            *followed.borrow(),
            ["paid"],
            "the page and the notice follow the payment, on the invoice as it now stands"
        );
        assert_ne!(get_invoice(&conn, id).unwrap().status, "void");
    }

    /// A gateway answering with one complete, unpaid session whose
    /// PaymentIntent is `payment_intent`, as Stripe's expanded list does.
    struct ProcessingGw(String);
    impl PaymentGateway for ProcessingGw {
        fn create_payment_link(&self, _i: &Invoice, _c: &Client) -> Result<PaymentLink> {
            unreachable!()
        }
        fn paid_sessions(&self, _id: &str) -> Result<Vec<PaidSession>> {
            unreachable!("a void asks for every checkout session at once")
        }
        fn checkout_sessions(&self, _id: &str) -> Result<CheckoutSessions> {
            crate::invoicing::stripe::parse_checkout_sessions(&format!(
                r#"{{"data":[{}]}}"#,
                self.0
            ))
        }
        fn deactivate_payment_link(&self, _id: &str) -> Result<()> {
            Ok(())
        }
    }

    const PROCESSING: &str = r#"{"id":"cs_1","status":"complete","payment_status":"unpaid","amount_total":10000,"payment_intent":{"id":"pi_1","status":"processing"}}"#;
    const FAILED: &str = r#"{"id":"cs_0","status":"complete","payment_status":"unpaid","amount_total":10000,"payment_intent":{"id":"pi_0","status":"requires_payment_method"}}"#;
    const CANCELLED: &str = r#"{"id":"cs_0","status":"complete","payment_status":"unpaid","amount_total":10000,"payment_intent":{"id":"pi_0","status":"canceled"}}"#;
    const UNREADABLE: &str = r#"{"id":"cs_9","status":"complete","payment_status":"unpaid","amount_total":10000,"payment_intent":"pi_9"}"#;

    fn check_with(conn: &Connection, id: i64, gateway: &ProcessingGw) -> Result<PaymentCheck> {
        check_payments(
            conn,
            &get_invoice(conn, id).unwrap(),
            "2026-08-06",
            Some(gateway),
            |_| unreachable!("nothing was recorded"),
        )
    }

    /// Stripe as a restricted key without PaymentIntent access sees it: the
    /// expanded list is refused, the plain one answers.
    struct RestrictedGw;
    impl PaymentGateway for RestrictedGw {
        fn create_payment_link(&self, _i: &Invoice, _c: &Client) -> Result<PaymentLink> {
            unreachable!()
        }
        fn paid_sessions(&self, _id: &str) -> Result<Vec<PaidSession>> {
            unreachable!("a void asks for every checkout session at once")
        }
        fn checkout_sessions(&self, id: &str) -> Result<CheckoutSessions> {
            crate::invoicing::stripe::checkout_sessions_from(id, |url| {
                Ok(match url.contains("expand") {
                    true => (reqwest::StatusCode::FORBIDDEN, "{}".into()),
                    false => (
                        reqwest::StatusCode::OK,
                        r#"{"data":[{"id":"cs_1","status":"complete","payment_status":"paid","amount_total":10000,"payment_intent":"pi_1"}]}"#.into(),
                    ),
                })
            })
        }
        fn deactivate_payment_link(&self, _id: &str) -> Result<()> {
            unreachable!("a paid invoice is not voided")
        }
    }

    #[test]
    fn a_key_that_cannot_read_payments_still_finds_a_paid_session_and_refuses() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        let err = check_payments(
            &conn,
            &get_invoice(&conn, id).unwrap(),
            "2026-08-06",
            Some(&RestrictedGw),
            |_| Vec::new(),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("Stripe has a payment of 100.00"),
            "{err}"
        );
        assert_eq!(paid_amount(&conn, id).unwrap(), 100.0);
    }

    #[test]
    fn a_busy_database_is_no_refusal_when_stripe_has_nothing_to_record() {
        let (dir, conn) = test_conn();
        let id = seed_sent(&conn);
        conn.busy_timeout(std::time::Duration::from_millis(20))
            .unwrap();
        let other = get_connection(&dir.path().join("t.db")).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let check = check_with(&conn, id, &ProcessingGw(String::new()));
        other.execute_batch("ROLLBACK").unwrap();
        assert_eq!(check.unwrap(), PaymentCheck::Clear);
    }

    #[test]
    fn a_failure_sqlite_already_rolled_back_is_the_one_reported() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        conn.execute_batch(
            "CREATE TRIGGER fails BEFORE INSERT ON invoice_payments
             BEGIN SELECT RAISE(ROLLBACK, 'disk trouble'); END",
        )
        .unwrap();
        let paid =
            r#"{"id":"cs_a","status":"complete","payment_status":"paid","amount_total":4000}"#;
        let err = check_with(&conn, id, &ProcessingGw(paid.into())).unwrap_err();
        assert!(err.to_string().contains("disk trouble"), "{err}");
        assert!(conn.is_autocommit());
    }

    #[test]
    fn a_payment_recorded_only_in_part_is_not_recorded_at_all() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        conn.execute_batch(
            "CREATE TRIGGER fails BEFORE INSERT ON invoice_payments
               WHEN NEW.stripe_checkout_session_id = 'cs_b'
             BEGIN SELECT RAISE(ABORT, 'disk trouble'); END",
        )
        .unwrap();
        let two = [
            r#"{"id":"cs_a","status":"complete","payment_status":"paid","amount_total":4000}"#,
            r#"{"id":"cs_b","status":"complete","payment_status":"paid","amount_total":6000}"#,
        ]
        .join(",");
        for _ in 0..2 {
            let err = check_with(&conn, id, &ProcessingGw(two.clone())).unwrap_err();
            assert!(err.to_string().contains("could not be recorded"), "{err}");
            assert_eq!(paid_amount(&conn, id).unwrap(), 0.0);
        }
    }

    #[test]
    fn a_bank_payment_that_failed_or_was_cancelled_leaves_the_invoice_voidable() {
        for session in [FAILED, CANCELLED] {
            let (_d, conn) = test_conn();
            let id = seed_sent(&conn);
            let gateway = ProcessingGw(session.into());
            assert_eq!(
                check_with(&conn, id, &gateway).unwrap(),
                PaymentCheck::Clear
            );
            void_invoice_with_teardown(
                &conn,
                id,
                "2026-08-06",
                Some(&gateway),
                Some(&FakePub::default()),
            )
            .unwrap();
            assert_eq!(get_invoice(&conn, id).unwrap().status, "void");
        }
    }

    #[test]
    fn a_new_attempt_after_a_failed_bank_payment_refuses_the_void() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        let err =
            check_with(&conn, id, &ProcessingGw(format!("{FAILED},{PROCESSING}"))).unwrap_err();
        assert!(err.to_string().contains("still processing"), "{err}");
    }

    #[test]
    fn a_bank_payment_whose_state_cannot_be_read_is_stripe_unchecked() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        let check = check_with(&conn, id, &ProcessingGw(UNREADABLE.into())).unwrap();
        assert!(matches!(check, PaymentCheck::Unchecked(_)), "{check:?}");
        assert!(
            check
                .caution()
                .unwrap()
                .starts_with("Stripe could not be checked"),
            "{check:?}"
        );
    }

    #[test]
    fn a_bank_transfer_still_processing_refuses_the_void_and_records_nothing() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        let err = check_payments(
            &conn,
            &get_invoice(&conn, id).unwrap(),
            "2026-08-06",
            Some(&ProcessingGw(PROCESSING.into())),
            |_| unreachable!("nothing was recorded"),
        )
        .unwrap_err();
        assert!(
            matches!(
                err,
                NigelError::Conflict {
                    code: "payment_processing",
                    ..
                }
            ),
            "{err:?}"
        );
        assert!(err.to_string().contains("still processing"), "{err}");
        assert_eq!(paid_amount(&conn, id).unwrap(), 0.0);
    }

    #[test]
    fn a_payment_entered_by_hand_is_not_called_stripe_s() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        crate::invoicing::invoices::record_payment(
            &conn,
            id,
            40.0,
            "2026-08-05",
            "other",
            None,
            "2026-08-05",
        )
        .unwrap();
        let err = check_payments(
            &conn,
            &get_invoice(&conn, id).unwrap(),
            "2026-08-06",
            Some(&FakeGw::default()),
            |_| unreachable!(),
        )
        .unwrap_err();
        assert!(!err.to_string().contains("Stripe"), "{err}");
        assert!(err.to_string().contains("recorded payments"), "{err}");
    }

    #[test]
    fn a_payment_that_cannot_be_recorded_refuses_rather_than_reading_as_unchecked() {
        let (dir, conn) = test_conn();
        let id = seed_sent(&conn);
        conn.busy_timeout(std::time::Duration::from_millis(20))
            .unwrap();
        let other = get_connection(&dir.path().join("t.db")).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let result = check_payments(
            &conn,
            &get_invoice(&conn, id).unwrap(),
            "2026-08-06",
            Some(&PaidGw),
            |_| unreachable!(),
        );
        other.execute_batch("ROLLBACK").unwrap();
        let err = result.unwrap_err();
        assert!(err.to_string().contains("could not be recorded"), "{err}");
    }

    #[test]
    fn stripe_that_cannot_be_checked_voids_but_never_says_nothing_is_owed() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        sent_to_pat_and_ops(&conn, id);
        let invoice = get_invoice(&conn, id).unwrap();
        assert_eq!(
            check_payments::<FakeGw>(&conn, &invoice, "2026-08-06", None, |_| Vec::new()).unwrap(),
            PaymentCheck::Unchecked("stripe_secret_key is not configured".into())
        );
        let down =
            check_payments(&conn, &invoice, "2026-08-06", Some(&DownGw), |_| Vec::new()).unwrap();
        assert!(down
            .caution()
            .unwrap()
            .contains("stripe request: timed out"));

        let mail = FakeMail::default();
        void_and_notify(&conn, id, Some(&DownGw), &mail);
        let text = &mail.sent.borrow()[0].3;
        assert!(!text.contains("Nothing is owed"), "{text}");
        assert!(
            text.contains(crate::invoicing::client_emails::PAYMENTS_UNCHECKED_LINE),
            "{text}"
        );
        assert!(!text.contains("turned off"), "{text}");
        assert_eq!(get_invoice(&conn, id).unwrap().status, "void");
    }

    #[test]
    fn a_draft_that_never_went_out_emails_nobody() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let mail = FakeMail::default();
        let audience = void_audience(&conn, &get_invoice(&conn, id).unwrap()).unwrap();
        assert!(audience.people.is_empty());
        assert!(!audience.guessed());
        assert_eq!(audience.nobody, Some("it was never sent"));
        let report = void_and_notify(&conn, id, Some(&FakeGw::default()), &mail);
        assert_eq!(report, CancellationEmails::default());
        assert!(mail.sent.borrow().is_empty());
    }

    #[test]
    fn an_invoice_nigel_did_not_send_emails_nobody() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        // What the InvoiceShelf import leaves: published, with no payment link.
        mark_published(&conn, id, "2026-06-01").unwrap();
        let audience = void_audience(&conn, &get_invoice(&conn, id).unwrap()).unwrap();
        assert!(audience.people.is_empty());
        assert_eq!(audience.nobody, Some("it was not sent from Nigel"));
        let mail = FakeMail::default();
        let report = void_and_notify(&conn, id, None::<&FakeGw>, &mail);
        assert_eq!(report, CancellationEmails::default());
        assert!(mail.sent.borrow().is_empty());
    }

    #[test]
    fn an_invoice_sent_before_sends_were_recorded_falls_back_to_the_contacts_today() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        let invoice = get_invoice(&conn, id).unwrap();
        let audience = void_audience(&conn, &invoice).unwrap();
        assert!(audience.guessed());
        assert_eq!(
            audience
                .addressees()
                .iter()
                .map(|a| (a.role, a.email.as_str()))
                .collect::<Vec<_>>(),
            [("to", "a@b.test")]
        );
        let refused =
            refuse_unseen_guess(&invoice, &audience, "Pass --email-guessed.").unwrap_err();
        assert!(
            matches!(
                refused,
                NigelError::Conflict {
                    code: "void_audience_guessed",
                    ..
                }
            ),
            "{refused:?}"
        );
        assert!(refused
            .to_string()
            .contains("was not voided and nobody was emailed"));
        assert!(refused.to_string().ends_with("Pass --email-guessed."));

        let mail = FakeMail::default();
        let report = void_and_notify(&conn, id, Some(&FakeGw::default()), &mail);
        assert_eq!(report.emailed.len(), 1);
        assert_eq!(mail.sent.borrow()[0].0, "a@b.test");
    }

    #[test]
    fn a_recorded_audience_is_not_a_guess() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        sent_to_pat_and_ops(&conn, id);
        let invoice = get_invoice(&conn, id).unwrap();
        let audience = void_audience(&conn, &invoice).unwrap();
        assert!(!audience.guessed());
        assert!(refuse_unseen_guess(&invoice, &audience, "").is_ok());
    }

    #[test]
    fn a_failed_email_is_reported_and_the_invoice_stays_void() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        sent_to_pat_and_ops(&conn, id);
        struct Refuses;
        impl Mailer for Refuses {
            fn send(&self, _mail: &OutgoingMail<'_>) -> Result<()> {
                Err(NigelError::MailRefused("mailgun 500: boom".into()))
            }
        }
        let report = void_and_notify(&conn, id, Some(&FakeGw::default()), &Refuses);
        assert!(report.emailed.is_empty());
        assert_eq!(
            report
                .not_emailed
                .iter()
                .map(|n| (n.addressee.email.as_str(), n.reason.as_str(), n.unconfirmed))
                .collect::<Vec<_>>(),
            [
                ("pat@acme.test", "mailgun 500: boom", false),
                ("ops@acme.test", "mailgun 500: boom", false)
            ]
        );
        assert_eq!(get_invoice(&conn, id).unwrap().status, "void");
    }

    #[test]
    fn a_timed_out_email_is_unconfirmed() {
        let (_d, conn) = test_conn();
        let id = seed_sent(&conn);
        sent_to_pat_and_ops(&conn, id);
        let mail = FakeMail {
            fail: true,
            ..FakeMail::default()
        };
        let report = void_and_notify(&conn, id, Some(&FakeGw::default()), &mail);
        assert!(report.not_emailed.iter().all(|n| n.unconfirmed));
        assert!(report.lines()[0].starts_with("Warning: it is not confirmed that"));
    }

    #[test]
    fn two_voids_at_once_leave_only_one_to_email() {
        for _ in 0..20 {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("t.db");
            let conn = get_connection(&path).unwrap();
            init_db(&conn).unwrap();
            run_migrations(&conn).unwrap();
            let id = seed_sent(&conn);
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
            let handles: Vec<_> = (0..2)
                .map(|_| {
                    let (path, barrier) = (path.clone(), barrier.clone());
                    std::thread::spawn(move || {
                        let conn = get_connection(&path).unwrap();
                        barrier.wait();
                        void_invoice_with_teardown(
                            &conn,
                            id,
                            "2026-08-06",
                            None::<&FakeGw>,
                            Some(&FakePub::default()),
                        )
                        .is_ok()
                    })
                })
                .collect();
            let voided = handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .filter(|ok| *ok)
                .count();
            assert_eq!(voided, 1);
        }
    }

    #[test]
    fn a_saved_template_that_cannot_say_payment_was_unchecked_is_named_first() {
        let (_d, conn) = test_conn();
        assert_eq!(owed_caution(&conn), None);
        crate::invoicing::email_templates::save(
            &conn,
            EmailKind::InvoiceVoided,
            "Cancelled: #${invoiceNumber}",
            "${greeting}\n\nInvoice #${invoiceNumber} is cancelled. Nothing is owed.\n\n${note}\n\n${signOff}",
        )
        .unwrap();
        let caution = owed_caution(&conn).unwrap();
        assert!(caution.contains("has no ${owedStatus}"), "{caution}");
    }
}
