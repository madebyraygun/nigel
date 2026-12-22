//! Invoices: the list, one invoice in full, the A/R aging report, the number
//! the next draft will get, and the writes — create, edit, void, pay, send and
//! sync.
//!
//! Every write answers the whole refreshed detail, because the status is
//! derived rather than set and almost every write moves it.
//!
//! Send and sync are the two that leave the machine. Both take their
//! collaborators as the `PaymentGateway`/`AssetPublisher`/`Mailer` traits —
//! `send_with` and `sync_with` are the seams — so the whole orchestration is
//! exercised with fakes and no test in this file can reach the network. Only
//! the two handlers build the real clients, from `invoicing_config()`.
//!
//! Every guard the detail response reports as a `can*` flag is 68.1's own
//! function, called rather than re-derived — `ensure_editable` blocks on
//! recorded payments as well as on status, and a status-only copy of that rule
//! in a client would disagree with the 409 it is meant to predict.

use std::time::Duration;

use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::error::NigelError;
use crate::invoicing::cancellation::{
    clean_cancel_note, ensure_shown, note_caution, Addressee, CancellationEmails, Opening,
};
use crate::invoicing::clients::get_client;
use crate::invoicing::email_templates::EmailKind;
use crate::invoicing::gateway::Unavailable;
use crate::invoicing::gateway::{AssetPublisher, Mailer, PaymentGateway};
use crate::invoicing::greeting::GreetingKind;
use crate::invoicing::greeting::{self, EmailPreview};
use crate::invoicing::invoices::{
    self as inv, AgingReport, InvoiceListRow, InvoiceUpdate, NewLineItem,
};
use crate::invoicing::reminders::{self, ReminderState};
use crate::invoicing::render::{render_invoice, RenderedInvoice};
use crate::invoicing::render_html::load_template;
use crate::invoicing::send::{
    preview_invoice_email, send_invoice_traced, SendFailure, SendStep, StepOutcome,
};
use crate::invoicing::sync::{sync_all_report_within, SyncReport};
use crate::invoicing::void::{
    check_payments, notify_void, owed_caution, refuse_unseen_guess, void_audience,
    void_invoice_with_teardown, VoidWords, GUESSED_AUDIENCE_NOTICE,
};
use crate::models::{Client, Invoice, InvoiceLineItem, InvoicePayment};
use crate::settings::InvoicingConfig;

use super::super::error::{ApiError, ApiErrorCode, ApiResult};
use super::super::extract::{ApiJson, ApiPath};
use super::super::state::AppState;
use super::{double_option, not_found_because, with_conn, with_conn_api, CancelRequest, Deleted};

pub fn routes() -> Router<AppState> {
    // The two literal paths are mounted before the `{number}` pattern. axum
    // prefers a literal segment either way; the order is here so that reading
    // the file cannot suggest otherwise, and a test pins the behaviour.
    Router::new()
        .route("/invoices", get(list).post(create))
        .route("/invoices/aging", get(aging))
        .route("/invoices/next-number", get(next_number))
        .route("/invoices/sync", post(sync))
        .route(
            "/invoices/{number}",
            get(detail).patch(update).delete(destroy),
        )
        .route("/invoices/{number}/send", post(send))
        .route("/invoices/{number}/email-preview", post(email_preview))
        .route("/invoices/{number}/duplicate", post(duplicate))
        .route("/invoices/{number}/void", post(void))
        .route("/invoices/{number}/void-recipients", get(void_recipients))
        .route("/invoices/{number}/pay", post(pay))
        .route("/invoices/{number}/reminders", put(set_reminders))
        .route("/invoices/{number}/preview", get(preview_html))
        .route("/invoices/{number}/preview.pdf", get(preview_pdf))
}

// ---------------------------------------------------------------------------
// Responses
// ---------------------------------------------------------------------------

/// One invoice with everything a detail screen prints.
///
/// The invoice's own fields are flattened, so `token` stays skipped and the
/// computed `publicUrl` is the only address that crosses the wire.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct InvoiceDetail {
    #[serde(flatten)]
    invoice: Invoice,
    client: Client,
    items: Vec<InvoiceLineItem>,
    payments: Vec<InvoicePayment>,
    paid: f64,
    balance: f64,
    /// Where the published page lives, or `null` when the invoice was never
    /// published or `public_base_url` is unset. Never an error: an unconfigured
    /// installation still has invoices worth looking at.
    public_url: Option<String>,
    can_edit: bool,
    can_send: bool,
    can_void: bool,
    can_pay: bool,
    can_delete: bool,
    /// Why `can_delete` is false, or `None` when it is true: the same reason
    /// and sentence the `409` on `DELETE` would answer with, so a screen can
    /// say why the control is off without asking the write first.
    delete_blocked: Option<DeleteBlocked>,
    /// The day `status` was derived on — the request's `asOf`, or the server's
    /// today. A screen that counts days to the due date counts from this, so
    /// "3 days overdue" and the `overdue` beside it agree.
    as_of: String,
    /// The greeting the most recent send opened its email with — the template
    /// with its placeholders as written, not the text a recipient read — or
    /// `null` when it had none or the invoice was never sent.
    email_greeting: Option<String>,
    /// Payment reminders for this invoice: both switches, the offsets already
    /// discharged, the ones still to come as of `as_of`, and why none are when
    /// none are.
    reminders: ReminderState,
    /// Why `reminders.pending` may not match settings.json: the file could not
    /// be read, so its deprecated `reminder_offsets` were not. Absent when it was.
    #[serde(skip_serializing_if = "Option::is_none")]
    reminders_warning: Option<String>,
}

/// A delete the detail already knows would be refused.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DeleteBlocked {
    /// `not_deletable` or `from_schedule` — `details.reason` on the `409`.
    reason: &'static str,
    /// The data layer's own sentence, which says what to do instead.
    message: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NextNumber {
    number: i64,
}

// ---------------------------------------------------------------------------
// Loading
// ---------------------------------------------------------------------------

/// The invoice behind a number, or a 404 that says it was the invoice missing.
fn find_invoice(conn: &Connection, number: i64) -> ApiResult<Invoice> {
    inv::get_invoice_by_number(conn, number).map_err(|e| not_found_because(e, "invoice_not_found"))
}

/// The whole invoice a screen renders, read on `today`.
///
/// The capability flags are asked of the **stored** row: what may be edited,
/// voided, paid or deleted is a fact about the record, and the derivation only
/// changes what a reader is told the invoice's state is.
fn detail_for(conn: &Connection, invoice: Invoice, today: &str) -> ApiResult<InvoiceDetail> {
    let client = get_client(conn, invoice.client_id)
        .map_err(|e| not_found_because(e, "client_not_found"))?;
    let items = inv::line_items(conn, invoice.id)?;
    let payments = inv::payments(conn, invoice.id)?;
    let paid = inv::paid_amount(conn, invoice.id)?;

    let can_edit = inv::ensure_editable(conn, &invoice).is_ok();
    let can_void = inv::ensure_voidable(conn, &invoice).is_ok();
    let not_void = inv::ensure_not_void(&invoice, "sent").is_ok();
    let can_send = not_void && client.email.is_some() && invoice.total > 0.0;
    let can_pay = not_void && inv::payment_amount(&invoice, paid, None).is_ok();
    let delete_blocked = inv::delete_blocker(conn, &invoice)?.map(|block| DeleteBlocked {
        reason: block.reason_code(),
        message: block.to_string(),
    });
    let can_delete = delete_blocked.is_none();
    let email_greeting = inv::email_greeting(conn, invoice.id)?;
    // Only what is still to come depends on settings, and pay and send read
    // the detail after their write has committed: a broken settings.json is
    // a warning on the screen, never a failed request that invites a retry.
    let (legacy, settings_warning) = match crate::settings::try_load_settings() {
        Ok(settings) => (settings.reminder_offsets, None),
        Err(e) => (
            None,
            Some(format!(
                "Upcoming reminders are shown without settings.json, which could not be read: {e}"
            )),
        ),
    };
    let (reminders, cadence_warning) =
        match reminders::reminder_policy_for_display(conn, legacy.as_deref()).and_then(
            |(policy, warning)| {
                reminders::reminder_state(conn, &invoice, paid, &policy, today)
                    .map(|state| (state, warning))
            },
        ) {
            Ok((state, warning)) => (state, warning.map(|w| format!("Upcoming reminders: {w}"))),
            Err(e) => (
                reminders::ReminderState::unknown(),
                Some(format!("Reminders could not be read: {e}")),
            ),
        };
    let reminders_warning = match (settings_warning, cadence_warning) {
        (Some(a), Some(b)) => Some(format!("{a} {b}")),
        (a, b) => a.or(b),
    };

    let invoice = inv::with_effective_status(invoice, paid, today);

    Ok(InvoiceDetail {
        public_url: public_url(&invoice),
        balance: invoice.total - paid,
        invoice,
        client,
        items,
        payments,
        paid,
        can_edit,
        can_send,
        can_void,
        can_pay,
        can_delete,
        delete_blocked,
        as_of: today.to_string(),
        email_greeting,
        reminders,
        reminders_warning,
    })
}

/// The published page's address, built from the token the response never
/// carries. `None` rather than an error when nothing has been configured — a
/// missing setting is a fact about the installation, not a failed request.
///
/// A base URL that cannot produce a working link is `None` for the same reason:
/// an absent address is a screen with no link on it, where a composed one is a
/// button that goes nowhere. The check is `build_clients`'s, so the read path
/// and the send path agree about which addresses are real.
fn public_url(invoice: &Invoice) -> Option<String> {
    invoice.published_at.as_ref()?;
    let base = crate::settings::invoicing_config().public_base_url?;
    crate::invoicing::r2::validate_public_base_url(&base).ok()?;
    Some(crate::invoicing::r2::public_url(&base, &invoice.token))
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// The list filters, taken as strings so a malformed one lands in the error
/// envelope instead of axum's plain-text `Query` rejection.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListQuery {
    status: Option<String>,
    client_id: Option<String>,
    as_of: Option<String>,
}

/// The day a read is asked about, `asOf` or the server's own — the same knob
/// the aging route has, so the two answer the same question about the same
/// invoice on the same day.
fn reference_day(as_of: Option<&str>) -> ApiResult<String> {
    match as_of {
        Some(value) => super::reports::parse_date("asOf", value),
        None => Ok(crate::clock::today()),
    }
}

async fn list(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
) -> ApiResult<Json<Vec<InvoiceListRow>>> {
    let client_id = query
        .client_id
        .as_deref()
        .map(|value| {
            value.parse::<i64>().map_err(|_| {
                ApiError::bad_request(format!(
                    "Invalid `clientId`: expected a client id, got \"{value}\"."
                ))
            })
        })
        .transpose()?;
    let today = reference_day(query.as_of.as_deref())?;

    let rows = with_conn_api(&state, move |conn| {
        // Filtering by a client that does not exist is a wrong question, not an
        // empty answer — the same reasoning `ensure_account_exists` applies to
        // the register.
        if let Some(id) = client_id {
            crate::invoicing::clients::ensure_client_exists(conn, id)
                .map_err(|e| not_found_because(e, "client_not_found"))?;
        }
        // `statuses_for` already refuses an unknown word by naming the legal
        // set, and that refusal is an `Invalid`, so it arrives as a 400.
        Ok(inv::list_invoices(
            conn,
            query.status.as_deref(),
            client_id,
            &today,
        )?)
    })
    .await?;
    Ok(Json(rows))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AsOfQuery {
    as_of: Option<String>,
}

async fn detail(
    State(state): State<AppState>,
    ApiPath(number): ApiPath<i64>,
    Query(query): Query<AsOfQuery>,
) -> ApiResult<Json<InvoiceDetail>> {
    let today = reference_day(query.as_of.as_deref())?;
    let detail = with_conn_api(&state, move |conn| {
        let invoice = find_invoice(conn, number)?;
        detail_for(conn, invoice, &today)
    })
    .await?;
    Ok(Json(detail))
}

async fn aging(
    State(state): State<AppState>,
    Query(query): Query<AsOfQuery>,
) -> ApiResult<Json<AgingReport>> {
    let as_of = reference_day(query.as_of.as_deref())?;
    let report = with_conn(&state, move |conn| inv::ar_aging_detail(conn, &as_of)).await?;
    Ok(Json(report))
}

/// The number the next draft will take. Reads the counter and reserves nothing,
/// so a form can show it before anyone commits to creating an invoice.
async fn next_number(State(state): State<AppState>) -> ApiResult<Json<NextNumber>> {
    let number = with_conn(&state, inv::next_number).await?;
    Ok(Json(NextNumber { number }))
}

// ---------------------------------------------------------------------------
// Writes
// ---------------------------------------------------------------------------

/// The data layer's conflict with the figures a screen would otherwise have to
/// read out of the sentence.
///
/// The code and the message stay exactly as the data layer wrote them — only
/// `details` grows, and only for the codes that carry a number worth rendering.
/// The enrichment lives here rather than in `NigelError::Conflict` because that
/// variant carries a code and a message and nothing else, and widening it for
/// three call sites that already hold the invoice is not worth it.
fn enrich_conflict(err: NigelError, invoice: &Invoice, paid: f64) -> ApiError {
    let details = match &err {
        NigelError::Conflict { code, .. } => match *code {
            "not_draft" => Some(serde_json::json!({
                "reason": code, "status": invoice.status,
            })),
            "has_payments" | "no_balance" => Some(serde_json::json!({
                "reason": code, "total": invoice.total, "paid": paid,
            })),
            _ => None,
        },
        _ => None,
    };
    match details {
        Some(details) => ApiError::conflict(err.to_string(), details),
        None => ApiError::from(err),
    }
}

/// A refused delete, plus the two facts a client needs to say something true
/// about it.
///
/// `enrich_conflict`'s job for `NigelError::Blocked`: the code and the sentence
/// stay the data layer's, and the route adds only what a screen would otherwise
/// have to guess. `canVoid` is `ensure_voidable` **called** — the same question
/// `nigel invoice delete` asks before it offers the same advice — because
/// "void it instead" is a dead end for an invoice with payments, which refuses
/// void as well. `status` carries the already-void case.
fn enrich_block(err: NigelError, conn: &Connection, invoice: &Invoice) -> ApiError {
    let NigelError::Blocked(block) = &err else {
        return ApiError::from(err);
    };
    let details = serde_json::json!({
        "reason": block.reason_code(),
        "status": invoice.status,
        "canVoid": inv::ensure_voidable(conn, invoice).is_ok(),
    });
    ApiError::conflict(err.to_string(), details)
}

fn default_currency() -> String {
    "USD".to_string()
}

/// Every date on this API is zero-padded `YYYY-MM-DD`.
///
/// This is the same parser `/api/reports` and the aging route use, not a second
/// one: the data layer's `validate_date` goes through chrono, which accepts and
/// normalizes `2026-4-1`, and the HTTP API is deliberately stricter with dates
/// than the CLI is — a terminal user typing a date deserves the padding done for
/// them; a JSON client sending one has a bug. `create_invoice` and
/// `record_payment` validate again on the way in.
fn checked_date(param: &str, value: &str) -> ApiResult<()> {
    super::reports::parse_date(param, value).map(|_| ())
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewInvoiceRequest {
    client_id: i64,
    issue_date: String,
    due_date: Option<String>,
    #[serde(default = "default_currency")]
    currency: String,
    items: Vec<NewLineItem>,
    notes: Option<String>,
    terms: Option<String>,
}

/// A new draft. The client, the line items, the dates and the currency are all
/// `create_invoice`'s own checks; the number comes from the counter it advances
/// in the same transaction, so a refused create reserves nothing.
async fn create(
    State(state): State<AppState>,
    ApiJson(new): ApiJson<NewInvoiceRequest>,
) -> ApiResult<(StatusCode, Json<InvoiceDetail>)> {
    checked_date("issueDate", &new.issue_date)?;
    if let Some(ref due) = new.due_date {
        checked_date("dueDate", due)?;
    }
    let detail = with_conn_api(&state, move |conn| {
        let id = inv::create_invoice(
            conn,
            new.client_id,
            &new.issue_date,
            new.due_date.as_deref(),
            &new.currency,
            &new.items,
            new.notes.as_deref(),
            new.terms.as_deref(),
        )
        // The only thing `create_invoice` looks up is the client.
        .map_err(|e| not_found_because(e, "client_not_found"))?;
        detail_for(conn, inv::get_invoice(conn, id)?, &crate::clock::today())
    })
    .await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

/// `POST /api/invoices/{number}/duplicate` — copy an invoice into a fresh draft.
///
/// Answers `201` with the whole new `InvoiceDetail`, the way `POST /api/invoices`
/// does, so a browser can navigate straight to it. The server's own today is the
/// new issue date, for `void`'s reason: the data layer takes its reference day as
/// a parameter and this is where that day comes from.
async fn duplicate(
    State(state): State<AppState>,
    ApiPath(number): ApiPath<i64>,
) -> ApiResult<(StatusCode, Json<InvoiceDetail>)> {
    let today = crate::clock::today();
    let detail = with_conn_api(&state, move |conn| {
        let source = find_invoice(conn, number)?;
        let id = inv::duplicate_invoice(conn, source.id, &today)?;
        detail_for(conn, inv::get_invoice(conn, id)?, &today)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

/// `items` is a whole-list replacement, matching the CLI's repeatable `--item`:
/// a per-row API would mean a client reconciling positions across two requests
/// and a server holding a half-edited invoice between them.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InvoicePatch {
    issue_date: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    due_date: Option<Option<String>>,
    currency: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    notes: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    terms: Option<Option<String>>,
    items: Option<Vec<NewLineItem>>,
}

impl InvoicePatch {
    /// Field for field into the data layer's update struct, with only the date
    /// shape checked on the way through — `update_invoice` validates the line
    /// items itself, so the CLI and the API refuse the same ones.
    fn into_update(self) -> ApiResult<InvoiceUpdate> {
        if let Some(ref issue) = self.issue_date {
            checked_date("issueDate", issue)?;
        }
        if let Some(Some(ref due)) = self.due_date {
            checked_date("dueDate", due)?;
        }
        Ok(InvoiceUpdate {
            issue_date: self.issue_date,
            due_date: self.due_date,
            currency: self.currency,
            notes: self.notes,
            terms: self.terms,
            items: self.items,
        })
    }
}

async fn update(
    State(state): State<AppState>,
    ApiPath(number): ApiPath<i64>,
    ApiJson(patch): ApiJson<InvoicePatch>,
) -> ApiResult<Json<InvoiceDetail>> {
    let update = patch.into_update()?;
    if update.is_empty() {
        return Err(ApiError::bad_request(
            "Nothing to update — provide at least one of `issueDate`, `dueDate`, `currency`, `notes`, `terms`, or `items`.",
        ));
    }

    let today = crate::clock::today();
    let detail = with_conn_api(&state, move |conn| {
        let invoice = find_invoice(conn, number)?;
        let paid = inv::paid_amount(conn, invoice.id)?;
        // `update_invoice` re-reads the row and runs `ensure_editable` inside
        // its own transaction, so draft-only is enforced against the current
        // status rather than anything the client sent — and this route must not
        // open a transaction of its own around it.
        inv::update_invoice(conn, invoice.id, &update, &today)
            .map_err(|e| enrich_conflict(e, &invoice, paid))?;
        detail_for(conn, find_invoice(conn, number)?, &today)
    })
    .await?;
    Ok(Json(detail))
}

/// What a void answers.
///
/// The refreshed detail is flattened rather than nested, because it is what this
/// route has always answered and a screen that reads `status` off the response
/// must keep working. What is added is the teardown: `paymentLinkUrl` is the
/// Stripe link that is *still live* — present only when one is, and absent when
/// it was deactivated or never existed — and `teardownWarnings` are the
/// sentences the CLI prints, verbatim.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct VoidResult {
    #[serde(flatten)]
    invoice: InvoiceDetail,
    #[serde(skip_serializing_if = "Option::is_none")]
    payment_link_url: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    teardown_warnings: Vec<String>,
    /// Who was emailed that the invoice is cancelled, and who was not.
    emails: CancellationEmails,
}

/// Who voiding an invoice would email.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct VoidRecipients {
    recipients: Vec<Addressee>,
    /// `true` when Nigel has no record of the send, so `recipients` is the
    /// client's contacts today; `notice` then says so.
    guessed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    notice: Option<&'static str>,
    /// Why nobody would be emailed, when `recipients` is empty.
    #[serde(skip_serializing_if = "Option::is_none")]
    nobody: Option<String>,
    /// How the email opens, unless a message replaces it.
    opening: String,
    /// What to know before confirming, such as Stripe that cannot be checked
    /// for a payment.
    cautions: Vec<String>,
    /// Shown beside the note field once a note is typed: a saved template
    /// that would leave it out.
    #[serde(skip_serializing_if = "Option::is_none")]
    note_caution: Option<String>,
}

/// `GET /api/invoices/{number}/void-recipients` — who a void would email,
/// for the confirmation to name before anything is done. Empty for an
/// invoice that was never sent.
async fn void_recipients(
    State(state): State<AppState>,
    ApiPath(number): ApiPath<i64>,
) -> ApiResult<Json<VoidRecipients>> {
    let stripe =
        crate::invoicing::wiring::optional_gateway(&crate::settings::invoicing_config()).is_some();
    let result = with_conn_api(&state, move |conn| {
        let invoice = find_invoice(conn, number)?;
        let audience = void_audience(conn, &invoice)?;
        let mut cautions = Vec::new();
        if invoice.stripe_payment_link_id.is_some() && !stripe {
            let check = crate::invoicing::void::PaymentCheck::Unchecked(
                "stripe_secret_key is not configured".into(),
            );
            cautions.extend(check.caution());
            if !audience.people.is_empty() {
                cautions.extend(owed_caution(conn));
            }
        }
        Ok(VoidRecipients {
            recipients: audience.addressees(),
            guessed: audience.guessed(),
            notice: audience.guessed().then_some(GUESSED_AUDIENCE_NOTICE),
            nobody: audience
                .nobody
                .map(|why| format!("Nobody will be emailed: {why}.")),
            opening: Opening::Plain.describe(),
            cautions,
            note_caution: (!audience.people.is_empty())
                .then(|| note_caution(conn, &[EmailKind::InvoiceVoided]))
                .flatten(),
        })
    })
    .await?;
    Ok(Json(result))
}

/// Cancel an invoice, and take down what it published.
///
/// `void_invoice` writes `voided_at` and lets `refresh_status` derive the status
/// from it, so the route passes the server's own today — the value `pay` passes
/// too. The teardown that follows is **best-effort**: it can reach Stripe and
/// R2, which makes this a blocking request like `send` (two calls, each bounded
/// by `invoicing::REQUEST_TIMEOUT`), but no failure out there changes the
/// answer. A void that could not deactivate the link is still a 200 carrying a
/// voided invoice and the URL a person has to open — failing the request would
/// claim the invoice is still open, which it is not.
async fn void(
    State(state): State<AppState>,
    ApiPath(number): ApiPath<i64>,
    body: axum::body::Bytes,
) -> ApiResult<Json<VoidResult>> {
    let request = CancelRequest::from_body(&body)?;
    let today = crate::clock::today();
    // Whatever this installation configured. Unlike send, nothing here is
    // required: `optional_gateway`/`optional_publisher` answer `None` and the
    // teardown reports what it could not reach.
    let config = crate::settings::invoicing_config();
    let gateway = crate::invoicing::wiring::optional_gateway(&config);
    let publisher = crate::invoicing::wiring::optional_publisher(&config);

    let data_dir = state.data_dir();
    let result = with_conn_api(&state, move |conn| {
        let mailer = crate::invoicing::wiring::mailer_setup(
            &config,
            &crate::invoicing::wiring::company_name(conn),
        );
        void_in_app(
            conn,
            number,
            &today,
            gateway.as_ref(),
            publisher.as_ref(),
            &request,
            mailer.as_ref().map(|(mail, _)| mail),
            &config,
            &data_dir,
        )
    })
    .await?;
    Ok(Json(result))
}

/// The void with its collaborators passed in — `send_with`'s seam, for the same
/// reason: everything below this line takes traits, so the teardown is tested
/// with fakes and no test in this file can reach the network.
#[cfg(test)]
fn void_with<G: PaymentGateway, P: AssetPublisher, M: Mailer>(
    conn: &Connection,
    number: i64,
    today: &str,
    gateway: Option<&G>,
    publisher: Option<&P>,
    request: &CancelRequest,
    mailer: std::result::Result<&M, &Unavailable>,
) -> ApiResult<VoidResult> {
    void_following(
        conn,
        number,
        today,
        gateway,
        publisher,
        request,
        mailer,
        |_| Vec::new(),
    )
}

/// The void as the handler runs it. A payment the Stripe check finds is
/// followed as `pay` and `sync` follow one: the client's page is republished
/// without its Pay button and the operator's notice is delivered.
#[allow(clippy::too_many_arguments)]
fn void_in_app<G: PaymentGateway, P: AssetPublisher, M: Mailer>(
    conn: &Connection,
    number: i64,
    today: &str,
    gateway: Option<&G>,
    publisher: Option<&P>,
    request: &CancelRequest,
    mailer: std::result::Result<&M, &Unavailable>,
    config: &crate::settings::InvoicingConfig,
    data_dir: &std::path::Path,
) -> ApiResult<VoidResult> {
    void_following(
        conn,
        number,
        today,
        gateway,
        publisher,
        request,
        mailer,
        |paid: &Invoice| {
            let mut warnings =
                crate::invoicing::wiring::republish_with(conn, paid, config, data_dir, publisher);
            warnings.extend(super::deliver_notices(conn));
            warnings
        },
    )
}

/// [`void_with`] with what follows a payment the Stripe check finds.
#[allow(clippy::too_many_arguments)]
fn void_following<G: PaymentGateway, P: AssetPublisher, M: Mailer>(
    conn: &Connection,
    number: i64,
    today: &str,
    gateway: Option<&G>,
    publisher: Option<&P>,
    request: &CancelRequest,
    mailer: std::result::Result<&M, &Unavailable>,
    after_payment: impl FnOnce(&Invoice) -> Vec<String>,
) -> ApiResult<VoidResult> {
    let invoice = find_invoice(conn, number)?;
    // The email's words and its audience are checked before anything is
    // committed.
    let note = clean_cancel_note(request.note.as_deref())?;
    let opening = Opening::from_request(request.message.as_deref(), GreetingKind::Invoice)?;
    let audience = void_audience(conn, &invoice)?;
    if request.emails() {
        if let Some(expected) = &request.expected {
            ensure_shown(expected, &audience.addressees())?;
        }
        if request.email.is_none() {
            refuse_unseen_guess(
                &invoice,
                &audience,
                "Send \"email\": true to email them, or \"email\": false to void it without email.",
            )?;
        }
    }
    let followed = std::cell::RefCell::new(Vec::new());
    let payments = check_payments(conn, &invoice, today, gateway, |paid| {
        let warnings = after_payment(paid);
        followed.borrow_mut().clone_from(&warnings);
        warnings
    })
    .map_err(|e| {
        let paid = inv::paid_amount(conn, invoice.id).unwrap_or_default();
        let warnings = followed.take();
        match warnings.is_empty() {
            true => enrich_conflict(e, &invoice, paid),
            false => ApiError::conflict(
                e.to_string(),
                serde_json::json!({
                    "reason": "has_payments",
                    "total": invoice.total,
                    "paid": paid,
                    "warnings": warnings,
                }),
            ),
        }
    })?;
    let paid = inv::paid_amount(conn, invoice.id)?;
    let outcome = void_invoice_with_teardown(conn, invoice.id, today, gateway, publisher)
        .map_err(|e| enrich_conflict(e, &invoice, paid))?;
    let mut emails = if request.emails() {
        notify_void(
            conn,
            &invoice,
            &outcome,
            &audience,
            &VoidWords {
                company: &crate::invoicing::wiring::company_name(conn),
                greeting: opening.as_greeting(),
                note: note.as_deref(),
                payments_checked: payments.checked(),
            },
            mailer,
        )
    } else {
        CancellationEmails::skipped(!audience.people.is_empty())
    };
    if !emails.emailed.is_empty() {
        if note.is_some() {
            emails
                .notes
                .extend(note_caution(conn, &[EmailKind::InvoiceVoided]));
        }
        if !payments.checked() {
            emails.notes.extend(owed_caution(conn));
        }
    }
    let mut teardown_warnings = outcome.warnings();
    teardown_warnings.extend(payments.caution());

    Ok(VoidResult {
        invoice: detail_for(conn, find_invoice(conn, number)?, today)?,
        payment_link_url: outcome.payment_link_url.clone(),
        teardown_warnings,
        emails,
    })
}

/// `DELETE /api/invoices/{number}` — remove a draft entered by mistake.
///
/// The opposite of void in every way that matters: no gateway, no publisher, no
/// network, and no row left behind. Everything that has been sent, paid or
/// voided refuses here as a 409 carrying `delete_blocker`'s reason and its own
/// sentence — the route adds nothing to either, because the rule has one home
/// and `canDelete` on the detail is that same guard called.
async fn destroy(
    State(state): State<AppState>,
    ApiPath(number): ApiPath<i64>,
) -> ApiResult<Json<Deleted>> {
    let id = with_conn_api(&state, move |conn| {
        let invoice = find_invoice(conn, number)?;
        inv::delete_invoice(conn, invoice.id).map_err(|e| enrich_block(e, conn, &invoice))?;
        Ok(invoice.id)
    })
    .await?;
    Ok(Deleted::new(id))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemindersRequest {
    enabled: bool,
}

/// `PUT /api/invoices/{number}/reminders` — the per-invoice reminders switch.
///
/// Takes the state to settle on rather than toggling, so a request sent twice
/// lands where it was aimed. Allowed on an invoice in any status: the switch
/// is a fact about the record, and the detail's `reminders.stopped` says
/// whether anything else is holding reminders back. The global switch is not
/// reachable from here.
async fn set_reminders(
    State(state): State<AppState>,
    ApiPath(number): ApiPath<i64>,
    ApiJson(request): ApiJson<RemindersRequest>,
) -> ApiResult<Json<InvoiceDetail>> {
    let today = crate::clock::today();
    let detail = with_conn_api(&state, move |conn| {
        let invoice = find_invoice(conn, number)?;
        reminders::set_reminders_enabled(conn, invoice.id, request.enabled, &today)?;
        detail_for(conn, invoice, &today)
    })
    .await?;
    Ok(Json(detail))
}

/// `amount` omitted means the whole outstanding balance, exactly as `--amount`
/// omitted does. `method` defaults to the one a bank transfer arrives as.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PayRequest {
    amount: Option<f64>,
    date: String,
    #[serde(default = "default_method")]
    method: String,
}

fn default_method() -> String {
    "direct_deposit".to_string()
}

/// What a recorded payment answers with: the refreshed invoice, and whatever
/// the republish behind it could not do.
///
/// `VoidResult`'s shape, for `VoidResult`'s reason — a best-effort step that
/// failed is a 200 carrying a correct invoice plus something a human has to do,
/// never a failed request. Flattened, so a client reading `.status` or
/// `.balance` off the pay response keeps working and the addition is additive.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PayResult {
    #[serde(flatten)]
    invoice: InvoiceDetail,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    republish_warnings: Vec<String>,
    /// Operator notices that could not be emailed; each is retried later.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    notice_warnings: Vec<String>,
}

/// `POST /api/invoices/{number}/pay` — record a payment, then correct the page.
///
/// **This route reaches the network.** A payment against a *published* invoice
/// re-renders the page and the PDF and puts them back, so it joins `send` and
/// `void` as a blocking request bounded by `invoicing::REQUEST_TIMEOUT` — two
/// uploads, about 60s at worst — and holds `db_gate` for that long. The
/// alternative was leaving the browser's page stale until the next sync, which
/// is the bug this exists to fix. A payment against an unpublished invoice
/// reaches nothing and is the write it always was.
async fn pay(
    State(state): State<AppState>,
    ApiPath(number): ApiPath<i64>,
    ApiJson(request): ApiJson<PayRequest>,
) -> ApiResult<Json<PayResult>> {
    // The method refusal is the data layer's, so the CLI and the API name the
    // same legal set. `record_payment` checks it again; asking here is what
    // keeps a request that cannot succeed from opening a connection at all.
    inv::validate_payment_method(&request.method)?;
    checked_date("date", &request.date)?;
    let today = crate::clock::today();

    // The config and the data directory are resolved **inside** the closure,
    // which runs after `with_conn_api` has taken the `db_gate` read guard. A
    // data-directory switch holds the write side, so a value read before the
    // wait belongs to the database this request is no longer serving — the
    // payment would record in the new books while the republish loaded its
    // template and its bucket from the old ones, and publish a wrongly branded
    // page. `state.data_dir()` is the same source `send_with` reads for the
    // same reason: it follows `db_path`, which the switch rebinds under the
    // write guard.
    let result = with_conn_api(&state, {
        let state = state.clone();
        move |conn| {
            let cfg = crate::settings::invoicing_config();
            let publisher = crate::invoicing::wiring::optional_publisher(&cfg);
            pay_with(
                conn,
                number,
                &request,
                publisher.as_ref(),
                &cfg,
                &state.data_dir(),
                &today,
            )
        }
    })
    .await?;
    Ok(Json(result))
}

/// The pay with its publisher, its config and its data directory passed in,
/// which is what makes the republish testable without a network and without an
/// ambient settings file — the seam `void_with` and `send_with` established.
fn pay_with<P: AssetPublisher>(
    conn: &Connection,
    number: i64,
    request: &PayRequest,
    publisher: Option<&P>,
    cfg: &InvoicingConfig,
    data_dir: &std::path::Path,
    today: &str,
) -> ApiResult<PayResult> {
    let invoice = find_invoice(conn, number)?;
    let paid = inv::paid_amount(conn, invoice.id)?;
    let amount = inv::payment_amount(&invoice, paid, request.amount)
        .map_err(|e| enrich_conflict(e, &invoice, paid))?;
    inv::record_payment(
        conn,
        invoice.id,
        amount,
        &request.date,
        &request.method,
        None,
        today,
    )
    .map_err(|e| enrich_conflict(e, &invoice, paid))?;

    // After the write has committed, and unable to undo it: the CLI layer owns
    // the resolution and the sentences, so a terminal and a browser describe the
    // same republish identically.
    let refreshed = find_invoice(conn, number)?;
    let republish_warnings =
        crate::invoicing::wiring::republish_with(conn, &refreshed, cfg, data_dir, publisher);
    Ok(PayResult {
        invoice: detail_for(conn, refreshed, today)?,
        republish_warnings,
        notice_warnings: super::deliver_notices(conn),
    })
}

// ---------------------------------------------------------------------------
// Send and sync
// ---------------------------------------------------------------------------

/// The whole body of a send request. Any other field is a `400`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SendRequest {
    /// Absent or `false` refuses the request and sends nothing.
    #[serde(default)]
    confirm: bool,
    /// The email's opening paragraph: absent is the saved default, `""` is
    /// none, anything else is that text, trimmed.
    greeting: Option<String>,
}

/// The body of an email preview request. Any other field is a `400`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EmailPreviewRequest {
    /// The same rule as [`SendRequest::greeting`].
    greeting: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SendStepResult {
    step: SendStep,
    outcome: StepOutcome,
}

/// What a completed send answers with: the refreshed invoice, because the
/// status has just moved, and the trace, because "done" is not what a screen
/// wants to say about an operation with seven steps and three third parties in
/// it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SendResult {
    invoice: InvoiceDetail,
    public_url: String,
    payment_link_url: Option<String>,
    steps: Vec<SendStepResult>,
    /// Configuration the send went ahead with but the operator should look at
    /// — a from address off the Mailgun domain. Data rather than a log line,
    /// the way a void's `teardownWarnings` are, because the server's stderr is
    /// not somewhere a browser can read.
    config_warnings: Vec<String>,
    /// What the send itself went ahead despite: a letterhead logo that could
    /// not be published beside the page, which leaves the page carrying it
    /// inline. Separate from `configWarnings` because it is not about a
    /// setting — nothing is misconfigured, an upload did not work.
    ///
    /// Always serialized, empty and all, because `configWarnings` beside it is:
    /// one struct answering the same question two ways is how a client ends up
    /// with an `undefined` where it expected a list.
    warnings: Vec<String>,
}

/// The refusal a send or sync gets when a setting it needs is not set.
///
/// Key names only — the values never leave the process, and the names are
/// already public in `docs/invoicing.md`.
pub(super) fn not_configured(what: &str, step: &str, missing: &[&'static str]) -> ApiError {
    ApiError::conflict(
        format!(
            "{what} is not configured: missing {} (set each one in settings.json or the matching NIGEL_ env var)",
            missing.join(", ")
        ),
        serde_json::json!({
            "reason": "send_not_configured",
            "step": step,
            "missing": missing,
        }),
    )
}

/// `build_clients` and `build_document_clients` can refuse a *set but wrong*
/// value — a display name or a reply-to carrying a line break, which is header
/// injection. That is a different thing to say than "you have not set a key",
/// so it gets its own reason word beside `send_not_configured`, at the same step.
pub(super) fn misconfigured(err: NigelError, step: &str) -> ApiError {
    match err {
        NigelError::Invalid(message) => ApiError::conflict(
            message,
            serde_json::json!({
                "reason": "send_misconfigured",
                "step": step,
            }),
        ),
        other => other.into(),
    }
}

/// `POST /api/invoices/{number}/send` — the whole publish, inside the request.
///
/// The `confirm` flag is checked first and nothing else happens without it:
/// "send requires explicit confirmation" is a property of the endpoint rather
/// than a convention of whichever screen calls it, so an accidental `curl` is a
/// no-op instead of an invoice in a client's inbox.
///
/// It blocks rather than queueing because there is nothing a job registry would
/// hold that the invoice row does not: `published_at` and
/// `stripe_payment_link_url` are the durable state, and two sources of truth for
/// "did this go out" is how they drift. The gateway clients are synchronous
/// `reqwest::blocking` and `with_conn_api` is already `spawn_blocking`, so the
/// work lands on that pool either way; what makes the open request bounded is
/// `invoicing::REQUEST_TIMEOUT` on each of the five calls it makes — two to
/// Stripe, two to R2, one to Mailgun — for a ceiling of about 150s plus
/// rendering. There is no deadline over the whole orchestration on purpose: a
/// run cut off part-way would leave the caller unable to say which steps had
/// happened, which is the one thing the trace exists to answer.
async fn send(
    State(state): State<AppState>,
    ApiPath(number): ApiPath<i64>,
    ApiJson(request): ApiJson<SendRequest>,
) -> ApiResult<Json<SendResult>> {
    if !request.confirm {
        return Err(ApiError::bad_request(
            "Sending an invoice requires an explicit confirmation: post {\"confirm\": true}.",
        )
        .with_details(serde_json::json!({ "reason": "confirmation_required" })));
    }

    let config = crate::settings::invoicing_config();
    let status = crate::settings::invoicing_status(&config);
    if !status.send_configured {
        return Err(not_configured(
            "Sending invoices",
            SendStep::Config.as_str(),
            &status.missing,
        ));
    }
    let contact_email = crate::invoicing::wiring::contact_email_for_preview(&config).0;
    // `build_clients` refuses an unusable `public_base_url` too, but its
    // sentence quotes the value for the terminal that is answering whoever
    // typed the command. No response carries a configured setting, so the same
    // refusal is answered here in the key-and-defect wording instead.
    if let Some(defect) = config
        .public_base_url
        .as_deref()
        .and_then(crate::invoicing::r2::public_base_url_defect)
    {
        return Err(ApiError::conflict(
            defect,
            serde_json::json!({
                "reason": "invalid_public_base_url",
                "step": SendStep::Config.as_str(),
            }),
        ));
    }
    // One extra connection open on a request about to make five network calls,
    // and it keeps `build_clients` — and its 409 — outside the database work
    // below. It is the same constructor `nigel invoice send` uses, kept rather
    // than reimplemented so the two front ends build the same clients.
    let company = with_conn(&state, |conn| {
        Ok(crate::invoicing::wiring::company_name(conn))
    })
    .await?;
    let clients = crate::invoicing::wiring::build_clients(config, &company)
        .map_err(|e| misconfigured(e, SendStep::Config.as_str()))?;
    let today = crate::clock::today();
    let warnings = clients.warnings().to_vec();

    let mut result = with_conn_api(&state, {
        let state = state.clone();
        move |conn| {
            send_with(
                conn,
                &state.data_dir(),
                number,
                &today,
                &contact_email,
                request.greeting.as_deref(),
                clients.stripe(),
                clients.r2(),
                clients.mail(),
            )
        }
    })
    .await?;
    result.config_warnings = warnings;
    Ok(Json(result))
}

/// The send with its three collaborators passed in, which is what makes the
/// orchestration testable without a network: the handler resolves the settings
/// and builds the real clients, and everything below this line takes traits.
#[allow(clippy::too_many_arguments)]
fn send_with<G: PaymentGateway, P: AssetPublisher, M: Mailer>(
    conn: &Connection,
    data_dir: &std::path::Path,
    number: i64,
    today: &str,
    contact_email: &str,
    greeting: Option<&str>,
    gateway: &G,
    publisher: &P,
    mailer: &M,
) -> ApiResult<SendResult> {
    // The only lookup this route owes the orchestration: `send_invoice_traced`
    // works from an id, and the URL carries a number. Every *guard* below it —
    // void, the client's address, an invoice with nothing to charge — is the
    // traced precheck's, called once, and the precheck runs before any network
    // call, so a refusal still costs nothing.
    let invoice = find_invoice(conn, number).map_err(|e| e.at_step(SendStep::Load))?;
    let greeting = greeting::invoice_default(conn)
        .and_then(|default| {
            greeting::resolve_greeting(greeting, &default, greeting::GreetingKind::Invoice)
        })
        .map_err(|e| ApiError::from(e).at_step(SendStep::Precheck))?;
    // Loaded before the Stripe link, so a broken override costs no link, no
    // upload and no email.
    let template = load_template(data_dir)?;
    let profile = crate::invoicing::wiring::company_profile(conn);
    let branding = profile.branding(&template, contact_email);

    let outcome = send_invoice_traced(
        conn,
        invoice.id,
        today,
        &branding,
        greeting.as_deref(),
        gateway,
        publisher,
        mailer,
    )
    .map_err(|failure| send_error(conn, &invoice, failure))?;

    Ok(SendResult {
        invoice: detail_for(conn, find_invoice(conn, number)?, today)?,
        public_url: outcome.public_url,
        payment_link_url: outcome.payment_link_url,
        steps: outcome
            .steps
            .into_iter()
            .map(|(step, outcome)| SendStepResult { step, outcome })
            .collect(),
        // Filled in by the handler, which is where the configuration was read.
        config_warnings: Vec::new(),
        warnings: outcome.warnings,
    })
}

/// The step-to-status mapping is `From<SendFailure>`'s; this adds the one piece
/// of context only the route holds — which client needs an email address —
/// because that refusal is a link to a form, not a sentence to read.
fn send_error(conn: &Connection, invoice: &Invoice, failure: SendFailure) -> ApiError {
    match missing_email_error(conn, invoice, &failure.source, Some(failure.step)) {
        Some(error) => error,
        None => ApiError::from(failure),
    }
}

/// A client with no address, answered with the client to link to, or `None`
/// for any other error.
fn missing_email_error(
    conn: &Connection,
    invoice: &Invoice,
    source: &NigelError,
    step: Option<SendStep>,
) -> Option<ApiError> {
    if !matches!(
        source,
        NigelError::Conflict {
            code: "client_missing_email",
            ..
        }
    ) {
        return None;
    }
    let client = get_client(conn, invoice.client_id).ok()?;
    let mut details = serde_json::json!({
        "reason": "client_missing_email",
        "clientId": client.id,
        "clientName": client.name,
    });
    if let Some(step) = step {
        details["step"] = serde_json::json!(step.as_str());
    }
    Some(ApiError::conflict(source.to_string(), details))
}

/// `POST /api/invoices/{number}/email-preview` — the email a send would
/// deliver, from the subject and body functions the send uses. It needs no
/// invoicing configuration and makes no network call: nothing is published,
/// charged or emailed. An invoice the send would refuse is refused here with
/// the send's error.
async fn email_preview(
    State(state): State<AppState>,
    ApiPath(number): ApiPath<i64>,
    ApiJson(request): ApiJson<EmailPreviewRequest>,
) -> ApiResult<Json<EmailPreview>> {
    let preview = with_conn_api(&state, move |conn| {
        email_preview_for(conn, number, request.greeting.as_deref())
    })
    .await?;
    Ok(Json(preview))
}

fn email_preview_for(
    conn: &Connection,
    number: i64,
    greeting: Option<&str>,
) -> ApiResult<EmailPreview> {
    let invoice = find_invoice(conn, number)?;
    let greeting = greeting::resolve_greeting(
        greeting,
        &greeting::invoice_default(conn)?,
        greeting::GreetingKind::Invoice,
    )?;
    let profile = crate::invoicing::wiring::company_profile(conn);
    preview_invoice_email(
        conn,
        invoice.id,
        profile.name(),
        profile.payment_instructions(),
        greeting.as_deref(),
    )
    .map_err(|e| missing_email_error(conn, &invoice, &e, None).unwrap_or_else(|| e.into()))
}

/// `POST /api/invoices/sync` — pull Stripe payments and record them.
///
/// No confirmation: the run is idempotent by checkout session id (it already
/// happens at every CLI launch), and it writes only payments Stripe says were
/// taken.
/// A completed sync, plus whatever the republishes behind it could not do.
///
/// Flattened over `SyncReport`, so `recorded`, `invoicesChecked`, `failures` and
/// `recordedInvoices` stay where they were and the warnings are additive — the
/// rule the per-invoice failures already follow, because a browser cannot read
/// the server's stderr.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SyncResult {
    #[serde(flatten)]
    report: SyncReport,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    republish_warnings: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    notice_warnings: Vec<String>,
}

async fn sync(State(state): State<AppState>) -> ApiResult<Json<SyncResult>> {
    // The gateway is the one thing resolved before the gate, because an
    // unconfigured installation owes the caller a refusal rather than a wait.
    let Some(secret_key) = crate::settings::invoicing_config().stripe_secret_key else {
        return Err(not_configured(
            "Payment sync",
            SendStep::Config.as_str(),
            &["stripe_secret_key"],
        ));
    };
    let gateway = crate::invoicing::stripe::StripeClient { secret_key };
    let today = crate::clock::today();

    let result = with_conn_api(&state, {
        let state = state.clone();
        move |conn| {
            // Read under the gate, for the reason `pay` reads under it.
            let cfg = crate::settings::invoicing_config();
            let publisher = crate::invoicing::wiring::optional_publisher(&cfg);
            let report = sync_with(conn, &today, &gateway)?;
            // Every invoice the run moved gets its page corrected, for the
            // reason `pay` does: a client following their bookmark must not see
            // a balance they have already settled.
            let republish_warnings = crate::invoicing::wiring::republish_all_with(
                conn,
                &report.recorded_invoices,
                &cfg,
                &state.data_dir(),
                publisher.as_ref(),
            );
            Ok(SyncResult {
                report,
                republish_warnings,
                notice_warnings: super::deliver_notices(conn),
            })
        }
    })
    .await?;
    Ok(Json(result))
}

/// How long a sync request may spend at the gateway in total.
///
/// One invoice is bounded by `invoicing::REQUEST_TIMEOUT`; without a deadline
/// for the run, N open invoices would be N × 30s of an open request holding
/// `db_gate` — which blocks encrypting, decrypting and switching data
/// directories for as long as it lasts. Invoices the budget did not reach come
/// back as failures, so the report still accounts for all of them and a second
/// call picks up where this one stopped.
const SYNC_BUDGET: Duration = Duration::from_secs(60);

/// Sync with the gateway passed in, for the same reason [`send_with`] takes
/// three: a test drives the whole route with fakes and no network.
///
/// Per-invoice failures ride back in the report — one deleted payment link must
/// not hide the payments the run did record — and only a run where every
/// invoice failed is an error.
fn sync_with<G: PaymentGateway>(
    conn: &Connection,
    today: &str,
    gateway: &G,
) -> ApiResult<SyncReport> {
    sync_all_report_within(conn, today, gateway, SYNC_BUDGET).map_err(|err| match err {
        // A failure reading the books is ours, not Stripe's.
        NigelError::Db(_) => ApiError::from(err),
        other => ApiError::new(ApiErrorCode::UpstreamFailed, other.to_string())
            .with_details(serde_json::json!({ "service": "stripe" })),
    })
}

// ---------------------------------------------------------------------------
// Preview
// ---------------------------------------------------------------------------

/// Render an invoice through the seam `send` publishes through.
///
/// No gateway is passed in, which is the proof it makes no network call, and no
/// invoicing config is required: an unset `from_email` renders the same visible
/// placeholder `nigel invoice preview` prints a notice about.
fn render(
    conn: &Connection,
    data_dir: &std::path::Path,
    number: i64,
) -> ApiResult<RenderedInvoice> {
    let invoice = find_invoice(conn, number)?;
    let client = get_client(conn, invoice.client_id)
        .map_err(|e| not_found_because(e, "client_not_found"))?;

    // Loaded before anything is rendered, so a broken override is a 400 naming
    // the path rather than a page nobody approved.
    let template = load_template(data_dir)?;
    let profile = crate::invoicing::wiring::company_profile(conn);
    let (contact_email, _placeholder) =
        crate::invoicing::wiring::contact_email_for_preview(&crate::settings::invoicing_config());
    let branding = profile.branding(&template, &contact_email);

    Ok(render_invoice(
        conn,
        &invoice,
        &client,
        crate::invoicing::render::pay_button_for(&invoice),
        &branding,
    )?)
}

async fn preview_html(
    State(state): State<AppState>,
    ApiPath(number): ApiPath<i64>,
) -> ApiResult<Response> {
    let rendered = with_conn_api(&state, {
        let state = state.clone();
        // The data directory is read inside the closure, under the same guard
        // the connection is opened under: a data-directory switch landing
        // between the two would render the new database's invoice through the
        // old directory's template.
        move |conn| render(conn, &state.data_dir(), number)
    })
    .await?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            // The SPA frames this in a sandboxed iframe, but the route is also
            // openable in a tab, where the document would otherwise be a
            // same-origin page rendering database text.
            (header::CONTENT_SECURITY_POLICY, "sandbox"),
            // Overriding the blanket `DENY`, which blocks same-origin framing
            // too and would leave the SPA's preview iframe blank. `nosniff`
            // comes from that same middleware and is not restated here.
            (header::X_FRAME_OPTIONS, "SAMEORIGIN"),
        ],
        rendered.html,
    )
        .into_response())
}

async fn preview_pdf(
    State(state): State<AppState>,
    ApiPath(number): ApiPath<i64>,
) -> ApiResult<Response> {
    let bytes = with_conn_api(&state, {
        let state = state.clone();
        move |conn| {
            // The same sentence the CLI prints, answered the way `exports.rs`
            // answers it: HTML still renders in such a build, only the PDF
            // cannot.
            render(conn, &state.data_dir(), number)?
                .pdf
                .ok_or_else(|| ApiError::feature_disabled(crate::reports::PDF_DISABLED_MESSAGE))
        }
    })
    .await?;

    Ok((
        [
            (header::CONTENT_TYPE, "application/pdf".to_string()),
            (
                header::CONTENT_DISPOSITION,
                // Nothing from the database reaches the header: the stem is a
                // fixed string and the number is digits.
                format!("attachment; filename=\"invoice-{number}.pdf\""),
            ),
        ],
        Body::from(bytes),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use crate::server::testutil::*;
    use crate::server::AppState;
    use crate::settings::InvoicingConfig;
    use axum::http::StatusCode;
    use serde_json::json;

    #[tokio::test]
    async fn invoices_list_is_newest_first_and_carries_the_balance() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let body = ok_json(&app, "/api/invoices?asOf=2026-03-15", &token).await;
        let rows = body.as_array().expect("a bare array");
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0]["number"], 1252);
        assert_eq!(rows[5]["number"], 1247);

        let partial = &rows[2];
        assert_eq!(partial["number"], 1250);
        assert_eq!(partial["status"], "partial");
        assert_eq!(partial["total"], 3200.0);
        assert_eq!(partial["paid"], 2000.0);
        assert_eq!(partial["balance"], 1200.0);
        assert_eq!(partial["clientName"], "Acme Co");
    }

    #[tokio::test]
    async fn the_list_can_be_filtered_by_status_and_client() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let open = ok_json(&app, "/api/invoices?status=open&asOf=2026-03-15", &token).await;
        let numbers: Vec<i64> = open
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["number"].as_i64().unwrap())
            .collect();
        assert_eq!(numbers, vec![1251, 1250, 1249], "{open}");

        let draft = ok_json(&app, "/api/invoices?status=draft&asOf=2026-03-15", &token).await;
        assert_eq!(draft.as_array().unwrap().len(), 1);
        assert_eq!(draft[0]["number"], 1252);

        // Acme Co is client 1: invoices 1251 and 1250.
        let acme = ok_json(&app, "/api/invoices?clientId=1&asOf=2026-03-15", &token).await;
        let numbers: Vec<i64> = acme
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["number"].as_i64().unwrap())
            .collect();
        assert_eq!(numbers, vec![1251, 1250], "{acme}");

        let both = ok_json(
            &app,
            "/api/invoices?clientId=1&status=sent&asOf=2026-03-15",
            &token,
        )
        .await;
        assert_eq!(both.as_array().unwrap().len(), 1);
        assert_eq!(both[0]["number"], 1251);
    }

    /// The same rows, read on two days. `asOf` is what lets a caller — the
    /// fixture capture above all — ask the question on a fixed day.
    #[tokio::test]
    async fn the_list_and_the_detail_read_overdue_on_the_day_they_are_asked_about() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        // 1250 is due 2026-03-20: partly paid and not yet late at AS_OF.
        let at_as_of = ok_json(&app, "/api/invoices?asOf=2026-03-15", &token).await;
        assert_eq!(at_as_of[2]["number"], 1250);
        assert_eq!(at_as_of[2]["status"], "partial");

        let later = ok_json(&app, "/api/invoices?asOf=2026-04-15", &token).await;
        assert_eq!(later[2]["number"], 1250);
        assert_eq!(later[2]["status"], "overdue");

        let detail = ok_json(&app, "/api/invoices/1250?asOf=2026-04-15", &token).await;
        assert_eq!(detail["status"], "overdue");
        // Still the invoice it was: reading it changed nothing.
        assert_eq!(detail["paid"], 2000.0);
        assert_eq!(detail["balance"], 1200.0);
        let unchanged = ok_json(&app, "/api/invoices/1250?asOf=2026-03-15", &token).await;
        assert_eq!(unchanged["status"], "partial");
    }

    #[tokio::test]
    async fn a_malformed_as_of_on_the_list_or_the_detail_is_a_400() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        for uri in [
            "/api/invoices?asOf=2026-4-1",
            "/api/invoices/1250?asOf=yesterday",
        ] {
            let (status, body) = get_json(&app, uri, &token).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {body}");
            assert_eq!(body["error"]["code"], "bad_request");
        }
    }

    #[tokio::test]
    async fn an_unknown_status_filter_is_a_400_naming_the_legal_set() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, body) = get_json(&app, "/api/invoices?status=pending", &token).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["error"]["code"], "bad_request");
        let message = body["error"]["message"].as_str().unwrap();
        for word in [
            "draft", "sent", "partial", "paid", "overdue", "void", "open",
        ] {
            assert!(message.contains(word), "{word} missing from {message}");
        }
    }

    #[tokio::test]
    async fn an_unknown_client_id_filter_is_a_404_not_an_empty_list() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, body) = get_json(&app, "/api/invoices?clientId=999999", &token).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "client_not_found");

        let (status, body) = get_json(&app, "/api/invoices?clientId=acme", &token).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }

    #[tokio::test]
    async fn an_invoice_detail_carries_items_payments_flags_and_no_token() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let body = ok_json(&app, "/api/invoices/1250?asOf=2026-03-15", &token).await;
        assert!(body.get("token").is_none(), "token leaked: {body}");

        // Flattened, so the invoice's own fields sit at the top level.
        assert_eq!(body["number"], 1250);
        assert_eq!(body["status"], "partial");
        assert_eq!(body["client"]["name"], "Acme Co");
        assert_eq!(body["items"].as_array().unwrap().len(), 2);
        assert_eq!(body["payments"].as_array().unwrap().len(), 1);
        assert_eq!(
            body["payments"][0]["stripeCheckoutSessionId"],
            "cs_test_seed_1250"
        );
        assert_eq!(body["paid"], 2000.0);
        assert_eq!(body["balance"], 1200.0);

        // Published, but no `public_base_url` is configured under TempConfig.
        assert!(body["publicUrl"].is_null(), "{body}");

        // Published and part-paid: editing is refused, voiding is refused,
        // and there is still a balance to settle.
        assert_eq!(body["canEdit"], false);
        assert_eq!(body["canVoid"], false);
        assert_eq!(body["canPay"], true);
        assert_eq!(body["canSend"], true);
        assert_eq!(body["canDelete"], false);
        assert_eq!(body["asOf"], "2026-03-15", "{body}");
    }

    fn turn_reminders_on(db_path: &std::path::Path) {
        let conn = crate::db::get_connection(db_path).expect("conn");
        crate::invoicing::reminders::switch_reminders_on(&conn, None, "2026-01-01")
            .expect("switch");
    }

    #[tokio::test]
    async fn the_detail_carries_reminder_state_and_reminders_are_off_by_default() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        // 1251: sent, due 2026-04-06, carrying a payment link.
        let body = ok_json(&app, "/api/invoices/1251?asOf=2026-04-01", &token).await;
        let reminders = &body["reminders"];
        assert_eq!(reminders["enabled"], true, "{body}");
        assert_eq!(reminders["globalEnabled"], false, "{body}");
        assert_eq!(reminders["stopped"], "global_off", "{body}");
        assert_eq!(reminders["history"], json!([]));
        assert_eq!(reminders["pending"], json!([]));
    }

    #[tokio::test]
    async fn the_detail_lists_discharged_and_pending_offsets_once_reminders_are_on() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        turn_reminders_on(&db_path);
        let (app, token) = app_for(&db_path);
        let conn = crate::db::open_connection(&db_path, None).expect("open db");
        let id = crate::invoicing::invoices::get_invoice_by_number(&conn, 1251)
            .unwrap()
            .id;
        conn.execute(
            "INSERT INTO invoice_reminders (invoice_id, offset_days, decided_on, outcome)
             VALUES (?1, -3, '2026-04-03', 'sent'), (?1, 1, '2026-04-14', 'superseded'),
                    (?1, 7, '2026-04-14', 'sent')",
            [id],
        )
        .unwrap();

        let body = ok_json(&app, "/api/invoices/1251?asOf=2026-04-15", &token).await;
        let reminders = &body["reminders"];
        assert_eq!(reminders["globalEnabled"], true, "{body}");
        assert!(reminders["stopped"].is_null(), "{body}");
        assert_eq!(
            reminders["history"],
            json!([
                {"offsetDays": -3, "decidedOn": "2026-04-03", "outcome": "sent"},
                {"offsetDays": 1, "decidedOn": "2026-04-14", "outcome": "superseded"},
                {"offsetDays": 7, "decidedOn": "2026-04-14", "outcome": "sent"},
            ])
        );
        assert_eq!(
            reminders["pending"],
            json!([
                {"offsetDays": 14, "dueOn": "2026-04-20"},
                {"offsetDays": 21, "dueOn": "2026-04-27"},
                {"offsetDays": 28, "dueOn": "2026-05-04"},
            ]),
            "the default cadence, its repeats shown a few at a time"
        );
        assert_eq!(reminders["then"], "every week until paid", "{body}");

        // The other reasons nothing is pending, read off the seeded invoices.
        for (number, stopped) in [
            (1247, "void"),
            (1248, "paid"),
            (1252, "draft"),
            (1249, "no_payment_link"),
        ] {
            let body = ok_json(&app, &format!("/api/invoices/{number}"), &token).await;
            assert_eq!(body["reminders"]["stopped"], stopped, "{number}: {body}");
            assert_eq!(body["reminders"]["pending"], json!([]), "{number}");
        }
    }

    #[tokio::test]
    async fn the_reminders_switch_settles_on_the_state_asked_for() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        turn_reminders_on(&db_path);
        let (app, token) = app_for(&db_path);
        let uri = "/api/invoices/1251/reminders";

        for _ in 0..2 {
            let (status, body) = put_json(&app, uri, &token, &json!({"enabled": false})).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(body["number"], 1251, "the whole detail: {body}");
            assert_eq!(body["reminders"]["enabled"], false);
            assert_eq!(body["reminders"]["stopped"], "invoice_off");
            assert_eq!(body["reminders"]["pending"], json!([]));
        }
        let read = ok_json(&app, "/api/invoices/1251", &token).await;
        assert_eq!(read["reminders"]["enabled"], false, "it persisted: {read}");

        let (status, body) = put_json(&app, uri, &token, &json!({"enabled": true})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["reminders"]["enabled"], true);
        assert!(body["reminders"]["stopped"].is_null(), "{body}");
    }

    #[tokio::test]
    async fn the_reminders_switch_refuses_a_bad_body_and_an_unknown_invoice() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, body) =
            put_json(&app, "/api/invoices/1251/reminders", &token, &json!({})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let (status, body) = put_json(
            &app,
            "/api/invoices/1251/reminders",
            &token,
            &json!({"enabled": "yes"}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

        let (status, body) = put_json(
            &app,
            "/api/invoices/9999/reminders",
            &token,
            &json!({"enabled": false}),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "invoice_not_found");
    }

    #[tokio::test]
    async fn a_draft_can_be_edited_and_a_void_one_can_do_nothing() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let draft = ok_json(&app, "/api/invoices/1252", &token).await;
        assert_eq!(draft["status"], "draft");
        assert_eq!(draft["canEdit"], true);
        assert_eq!(draft["canVoid"], true);
        assert_eq!(draft["canPay"], true);
        assert_eq!(draft["canDelete"], true);
        assert!(draft["deleteBlocked"].is_null(), "{draft}");
        // Never published, so no address to hand out.
        assert!(draft["publicUrl"].is_null(), "{draft}");

        let voided = ok_json(&app, "/api/invoices/1247", &token).await;
        assert_eq!(voided["status"], "void");
        for flag in ["canEdit", "canSend", "canVoid", "canPay", "canDelete"] {
            assert_eq!(voided[flag], false, "{flag} on a void invoice: {voided}");
        }

        // Globex has no email, so a send is refused before any network call.
        let overdue = ok_json(&app, "/api/invoices/1249", &token).await;
        assert!(overdue["client"]["email"].is_null());
        assert_eq!(overdue["canSend"], false);

        // Settled in full: nothing left to pay.
        let paid = ok_json(&app, "/api/invoices/1248", &token).await;
        assert_eq!(paid["status"], "paid");
        assert_eq!(paid["canPay"], false);
    }

    #[tokio::test]
    async fn a_public_url_is_built_from_the_configured_base() {
        let _config = TempConfig::new();
        let mut settings = crate::settings::load_settings();
        settings.public_base_url = Some("https://billing.example.test/i".to_string());
        crate::settings::save_settings(&settings).expect("settings");

        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);
        let conn = crate::db::open_connection(&db_path, None).expect("open db");
        let seeded = crate::invoicing::invoices::get_invoice_by_number(&conn, 1251).unwrap();

        let body = ok_json(&app, "/api/invoices/1251", &token).await;
        assert_eq!(
            body["publicUrl"],
            format!("https://billing.example.test/i/{}/index.html", seeded.token)
        );
        // The address, never the secret it is built from.
        assert!(body.get("token").is_none(), "{body}");
    }

    #[tokio::test]
    async fn an_unknown_invoice_number_is_a_404_with_a_reason() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, body) = get_json(&app, "/api/invoices/9999", &token).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(body["error"]["code"], "not_found");
        assert_eq!(body["error"]["details"]["reason"], "invoice_not_found");
    }

    #[tokio::test]
    async fn aging_takes_an_as_of_date_and_defaults_to_today() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let body = ok_json(&app, &format!("/api/invoices/aging?asOf={AS_OF}"), &token).await;
        assert_eq!(body["asOf"], AS_OF);
        // 1251 and 1250 are not yet due; 1249 is 44 days past.
        assert_eq!(body["outstanding"], 4010.0);
        let buckets = body["buckets"].as_array().expect("five buckets");
        assert_eq!(buckets.len(), 5);
        assert_eq!(buckets[0]["label"], "current");
        assert_eq!(buckets[0]["total"], 3050.0);
        assert_eq!(buckets[2]["label"], "31-60");
        assert_eq!(buckets[2]["total"], 960.0);

        let invoices = body["invoices"].as_array().expect("open invoices");
        assert_eq!(invoices.len(), 3);
        assert_eq!(invoices[0]["number"], 1249, "sorted by days past due");
        assert_eq!(invoices[0]["daysPastDue"], 44);

        // No `asOf` is the server's today, which the seeded books are behind.
        let today = ok_json(&app, "/api/invoices/aging", &token).await;
        assert!(today["asOf"].as_str().unwrap().len() == 10, "{today}");
    }

    #[tokio::test]
    async fn a_malformed_as_of_is_a_400() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        for value in ["2026-3-1", "March", "2026-13-01", ""] {
            let (status, body) =
                get_json(&app, &format!("/api/invoices/aging?asOf={value}"), &token).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "asOf={value}: {body}");
            assert_eq!(body["error"]["code"], "bad_request", "asOf={value}");
        }
    }

    /// axum prefers a literal segment over a pattern, and both of these would
    /// otherwise be read as invoice numbers — which `ApiPath<i64>` would refuse
    /// with a 400 rather than answering the report. `/invoices/sync` is the
    /// same shape and has a test of its own beside the send cases.
    #[tokio::test]
    async fn the_literal_paths_are_not_parsed_as_invoice_numbers() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let aging = ok_json(&app, "/api/invoices/aging", &token).await;
        assert!(aging.get("buckets").is_some(), "{aging}");

        let next = ok_json(&app, "/api/invoices/next-number", &token).await;
        assert_eq!(next["number"], 1253);
    }

    #[tokio::test]
    async fn next_number_reserves_nothing() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let first = ok_json(&app, "/api/invoices/next-number", &token).await;
        let second = ok_json(&app, "/api/invoices/next-number", &token).await;
        assert_eq!(first, second);
    }

    // -----------------------------------------------------------------------
    // Create and edit
    // -----------------------------------------------------------------------

    /// A body good enough to create an invoice, so a test that varies one field
    /// says what it is varying.
    fn new_invoice() -> serde_json::Value {
        serde_json::json!({
            "clientId": 1,
            "issueDate": "2026-04-01",
            "dueDate": "2026-05-01",
            "items": [
                { "description": "Consulting: April", "quantity": 10.0, "unitAmount": 150.0 },
                { "description": "Hosting", "quantity": 1.0, "unitAmount": 50.0 },
            ],
            "notes": "Thanks",
            "terms": "Net 30",
        })
    }

    #[tokio::test]
    async fn an_invoice_can_be_created_with_line_items() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let next = ok_json(&app, "/api/invoices/next-number", &token).await;
        let (status, created) = post_json(&app, "/api/invoices", &token, &new_invoice()).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");

        assert_eq!(created["number"], next["number"]);
        assert_eq!(created["status"], "draft");
        assert_eq!(created["total"], 1550.0);
        assert_eq!(created["subtotal"], 1550.0);
        assert_eq!(created["currency"], "USD", "the default");
        assert_eq!(created["client"]["name"], "Acme Co");
        assert_eq!(created["items"].as_array().unwrap().len(), 2);
        assert_eq!(created["items"][0]["lineTotal"], 1500.0);
        assert_eq!(created["notes"], "Thanks");
        assert_eq!(created["terms"], "Net 30");
        assert_eq!(created["paid"], 0.0);
        assert_eq!(created["balance"], 1550.0);
        // A draft has been published nowhere, so there is no address for it.
        assert!(created["publicUrl"].is_null(), "{created}");
        assert!(created.get("token").is_none(), "token leaked: {created}");
        assert_eq!(created["canEdit"], true);

        // And the counter moved, so the next draft gets the next number.
        let after = ok_json(&app, "/api/invoices/next-number", &token).await;
        assert_eq!(
            after["number"].as_i64().unwrap(),
            next["number"].as_i64().unwrap() + 1
        );
    }

    /// The CLI's `desc:qty:unit` splitting is an argv artifact; JSON has no such
    /// ambiguity, so a description reads as a description.
    #[tokio::test]
    async fn a_line_item_description_may_contain_a_colon() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (_, created) = post_json(&app, "/api/invoices", &token, &new_invoice()).await;
        assert_eq!(created["items"][0]["description"], "Consulting: April");
    }

    #[tokio::test]
    async fn a_malformed_invoice_is_a_400_before_anything_is_written() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let cases: [(&str, serde_json::Value); 5] = [
            ("no items", serde_json::json!({ "items": [] })),
            (
                "a zero total",
                serde_json::json!({ "items": [
                    { "description": "Work", "quantity": 0.0, "unitAmount": 150.0 }
                ] }),
            ),
            (
                "a malformed issue date",
                serde_json::json!({ "issueDate": "2026-4-1" }),
            ),
            (
                "a malformed due date",
                serde_json::json!({ "dueDate": "April" }),
            ),
            (
                "a bad currency",
                serde_json::json!({ "currency": "dollars" }),
            ),
        ];

        for (what, overrides) in cases {
            let mut body = new_invoice();
            for (key, value) in overrides.as_object().unwrap() {
                body[key] = value.clone();
            }
            let (status, json) = post_json(&app, "/api/invoices", &token, &body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{what}: {json}");
        }

        // Three ways a non-finite total arrives over HTTP. JSON cannot spell
        // NaN, but a literal can overflow, two finite factors can multiply past
        // f64::MAX, and two finite line totals can sum past it — any of which
        // would be stored as the total and serialized as `null` against a field
        // a client has typed as a number. Sent as raw text because `1e400` will
        // not compile as a Rust literal.
        let overflowing_literal = r#"{"clientId":1,"issueDate":"2026-04-01",
            "items":[{"description":"Work","quantity":1e400,"unitAmount":10.0}]}"#;
        let overflowing_product = r#"{"clientId":1,"issueDate":"2026-04-01",
            "items":[{"description":"Work","quantity":1e308,"unitAmount":1e308}]}"#;
        let overflowing_sum = r#"{"clientId":1,"issueDate":"2026-04-01","items":[
            {"description":"Big","quantity":1e154,"unitAmount":1e154},
            {"description":"Big","quantity":1e154,"unitAmount":1e154}]}"#;

        for body in [overflowing_literal, overflowing_product, overflowing_sum] {
            let (status, json) = send(
                &app,
                session_request("POST", "/api/invoices", &token, Some(body)),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {json}");
        }

        // Nothing above reserved a number.
        let next = ok_json(&app, "/api/invoices/next-number", &token).await;
        assert_eq!(next["number"], 1253);
    }

    /// The same rule on the edit half: `items` is a whole-list replacement, so
    /// it recomputes the total from whatever it is given.
    #[tokio::test]
    async fn patching_items_with_an_overflowing_product_is_a_400() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let body = r#"{"items":[{"description":"Work","quantity":1e308,"unitAmount":1e308}]}"#;
        let (status, json) = send(
            &app,
            session_request("PATCH", "/api/invoices/1252", &token, Some(body)),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{json}");

        // The draft still totals what it did, and its total is still a number.
        let draft = ok_json(&app, "/api/invoices/1252", &token).await;
        assert_eq!(draft["total"], 2400.0);
    }

    #[tokio::test]
    async fn creating_an_invoice_for_an_unknown_client_is_a_404() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let mut body = new_invoice();
        body["clientId"] = serde_json::json!(999999);
        let (status, json) = post_json(&app, "/api/invoices", &token, &body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{json}");
        assert_eq!(json["error"]["details"]["reason"], "client_not_found");
    }

    #[tokio::test]
    async fn patching_items_replaces_the_whole_list_and_recomputes_the_total() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        // 1252 is the seeded draft: one line at 2,400.
        let (status, patched) = patch_json(
            &app,
            "/api/invoices/1252",
            &token,
            &serde_json::json!({ "items": [
                { "description": "Brand refresh - deposit", "quantity": 1.0, "unitAmount": 3000.0 },
                { "description": "Rush fee", "quantity": 1.0, "unitAmount": 500.0 },
            ] }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{patched}");

        let items = patched["items"].as_array().expect("items");
        assert_eq!(items.len(), 2, "replaced, not appended: {patched}");
        assert_eq!(items[0]["position"], 0);
        assert_eq!(items[1]["position"], 1);
        assert_eq!(patched["subtotal"], 3500.0);
        assert_eq!(patched["total"], 3500.0);
        assert_eq!(patched["balance"], 3500.0);
    }

    /// A link is priced in the amount it was created with, so an edit that
    /// moves the total leaves it billing the wrong figure.
    #[tokio::test]
    async fn editing_the_total_clears_a_stale_stripe_payment_link() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = crate::db::open_connection(&db_path, None).expect("open db");
        let draft = crate::invoicing::invoices::get_invoice_by_number(&conn, 1252).unwrap();
        crate::invoicing::invoices::set_payment_link(
            &conn,
            draft.id,
            "plink_seed_1252",
            "https://buy.stripe.com/test_seed_1252",
        )
        .unwrap();
        drop(conn);

        let (app, token) = app_for(&db_path);
        let before = ok_json(&app, "/api/invoices/1252", &token).await;
        assert_eq!(
            before["stripePaymentLinkUrl"],
            "https://buy.stripe.com/test_seed_1252"
        );

        let (status, patched) = patch_json(
            &app,
            "/api/invoices/1252",
            &token,
            &serde_json::json!({ "items": [
                { "description": "Brand refresh - deposit", "quantity": 1.0, "unitAmount": 999.0 }
            ] }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{patched}");
        assert!(
            patched["stripePaymentLinkUrl"].is_null(),
            "a link billing 2,400 must not survive an edit to 999: {patched}"
        );
        assert!(patched["stripePaymentLinkId"].is_null(), "{patched}");
    }

    #[tokio::test]
    async fn a_patch_can_clear_a_due_date_and_omitting_it_leaves_it() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, dated) = patch_json(
            &app,
            "/api/invoices/1252",
            &token,
            &serde_json::json!({ "dueDate": "2026-04-12" }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{dated}");
        assert_eq!(dated["dueDate"], "2026-04-12");

        // Absent leaves it.
        let (_, renoted) = patch_json(
            &app,
            "/api/invoices/1252",
            &token,
            &serde_json::json!({ "notes": "Deposit only" }),
        )
        .await;
        assert_eq!(renoted["dueDate"], "2026-04-12");
        assert_eq!(renoted["notes"], "Deposit only");

        // Null clears it, so the invoice can never go overdue.
        let (_, cleared) = patch_json(
            &app,
            "/api/invoices/1252",
            &token,
            &serde_json::json!({ "dueDate": null }),
        )
        .await;
        assert!(cleared["dueDate"].is_null(), "{cleared}");
        assert_eq!(cleared["notes"], "Deposit only");
    }

    #[tokio::test]
    async fn an_all_absent_invoice_patch_is_a_400() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, body) =
            patch_json(&app, "/api/invoices/1252", &token, &serde_json::json!({})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }

    #[tokio::test]
    async fn patching_an_unknown_invoice_is_a_404_with_a_reason() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, body) = patch_json(
            &app,
            "/api/invoices/9999",
            &token,
            &serde_json::json!({ "notes": "hello" }),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "invoice_not_found");
    }

    #[tokio::test]
    async fn patching_a_published_invoice_is_a_409_naming_its_status() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, body) = patch_json(
            &app,
            "/api/invoices/1251",
            &token,
            &serde_json::json!({ "notes": "too late" }),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "not_draft");
        assert_eq!(body["error"]["details"]["status"], "sent");
    }

    #[tokio::test]
    async fn patching_a_void_invoice_is_a_409_void() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, body) = patch_json(
            &app,
            "/api/invoices/1247",
            &token,
            &serde_json::json!({ "notes": "cancelled" }),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "void");
    }

    /// An edit is blocked by recorded payments as well as by status, which is
    /// why `canEdit` is the guard called and not a status comparison.
    #[tokio::test]
    async fn patching_a_draft_that_has_payments_is_a_409_has_payments() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        // A payment against an unpublished draft leaves it a draft.
        let (status, paid) = post_json(
            &app,
            "/api/invoices/1252/pay",
            &token,
            &serde_json::json!({ "amount": 400.0, "date": "2026-03-14" }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{paid}");
        assert_eq!(paid["status"], "draft");
        assert_eq!(paid["canEdit"], false);
        // Still a draft, and still not deletable: the money is what refuses it.
        assert_eq!(paid["canDelete"], false);

        let (status, body) = patch_json(
            &app,
            "/api/invoices/1252",
            &token,
            &serde_json::json!({ "notes": "too late" }),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "has_payments");
        assert_eq!(body["error"]["details"]["paid"], 400.0);
        assert_eq!(body["error"]["details"]["total"], 2400.0);
    }

    // -----------------------------------------------------------------------
    // Delete
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn deleting_a_draft_removes_it_and_its_line_items() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let draft = ok_json(&app, "/api/invoices/1252", &token).await;
        assert_eq!(draft["canDelete"], true);

        let (status, body) = delete_json(&app, "/api/invoices/1252", &token).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["deleted"], true);
        assert_eq!(body["id"], draft["id"]);

        let (status, gone) = get_json(&app, "/api/invoices/1252", &token).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{gone}");
        assert_eq!(gone["error"]["details"]["reason"], "invoice_not_found");

        let conn = crate::db::get_connection(&db_path).expect("conn");
        let orphans: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM invoice_line_items li
                 LEFT JOIN invoices i ON i.id = li.invoice_id WHERE i.id IS NULL",
                [],
                |r| r.get(0),
            )
            .expect("count");
        assert_eq!(orphans, 0, "the line items went with the invoice");
    }

    /// A schedule-generated draft is still a draft, so the reason is the one
    /// thing that tells a screen why Delete is off — and that void is the way
    /// out. The detail answers with the same reason and sentence the `409`
    /// would.
    #[tokio::test]
    async fn a_schedule_generated_draft_says_why_it_cannot_be_deleted() {
        use crate::invoicing::schedules::{
            add_schedule, draft_due_schedules, Cadence, NewSchedule,
        };

        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let number = {
            let conn = crate::db::get_connection(&db_path).expect("conn");
            add_schedule(
                &conn,
                &NewSchedule {
                    client_id: 1,
                    cadence: Cadence::Monthly,
                    anchor_day: 1,
                    start_period: "2026-01-01".into(),
                    net_days: Some(30),
                    currency: "USD".into(),
                    notes: None,
                    terms: None,
                    autosend: false,
                    items: vec![crate::invoicing::invoices::NewLineItem {
                        description: "Retainer".into(),
                        quantity: 1.0,
                        unit_amount: 450.0,
                    }],
                },
            )
            .expect("schedule");
            let report = draft_due_schedules(&conn, "2026-01-15").expect("run");
            let id = report.generated[0].invoice_id;
            crate::invoicing::invoices::get_invoice(&conn, id)
                .expect("invoice")
                .number
        };
        let (app, token) = app_for(&db_path);

        let detail = ok_json(&app, &format!("/api/invoices/{number}"), &token).await;
        assert_eq!(detail["status"], "draft");
        assert_eq!(detail["canDelete"], false);
        assert_eq!(detail["canVoid"], true);
        assert_eq!(detail["deleteBlocked"]["reason"], "from_schedule");

        let (status, body) = delete_json(&app, &format!("/api/invoices/{number}"), &token).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "from_schedule");
        assert_eq!(
            detail["deleteBlocked"]["message"], body["error"]["message"],
            "the detail and the refusal say the same sentence"
        );
    }

    /// Every refusal is one 409 with one reason and the data layer's own
    /// sentence. No `count`: this block is about the invoice's own state.
    #[tokio::test]
    async fn a_sent_paid_or_void_invoice_refuses_deletion_with_one_reason() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        // 1247 void, 1248 paid, 1249 overdue, 1250 partial, 1251 sent.
        for number in [1247, 1248, 1249, 1250, 1251] {
            let detail = ok_json(
                &app,
                &format!("/api/invoices/{number}?asOf=2026-03-15"),
                &token,
            )
            .await;
            assert_eq!(detail["canDelete"], false, "#{number}: {detail}");
            assert_eq!(
                detail["deleteBlocked"]["reason"], "not_deletable",
                "#{number}: {detail}"
            );

            let (status, body) =
                delete_json(&app, &format!("/api/invoices/{number}"), &token).await;
            assert_eq!(status, StatusCode::CONFLICT, "#{number}: {body}");
            let details = &body["error"]["details"];
            assert_eq!(details["reason"], "not_deletable");
            assert!(
                details["count"].is_null(),
                "a state refusal counts nothing: {body}"
            );
            // The facts a client needs to say something true about it. Void is
            // a dead end for anything with payments, and the route reports
            // `ensure_voidable` rather than leaving it to be guessed at.
            assert_eq!(details["status"], detail["status"]);
            assert_eq!(details["canVoid"], detail["canVoid"]);
            assert_eq!(
                body["error"]["message"],
                "Cannot delete: invoice has been sent, paid or voided — only an unsent draft with no payments can be deleted"
            );
        }
    }

    #[tokio::test]
    async fn deleting_an_unknown_invoice_is_a_404_with_a_reason() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, body) = delete_json(&app, "/api/invoices/9999", &token).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "invoice_not_found");
    }

    /// The gap is the decision. A delete must not hand the number back out.
    #[tokio::test]
    async fn deleting_a_draft_leaves_the_number_counter_where_it_was() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let before = ok_json(&app, "/api/invoices/next-number", &token).await;
        let (status, body) = delete_json(&app, "/api/invoices/1252", &token).await;
        assert_eq!(status, StatusCode::OK, "{body}");

        let after = ok_json(&app, "/api/invoices/next-number", &token).await;
        assert_eq!(after["number"], before["number"]);
    }

    // -----------------------------------------------------------------------
    // Void and pay
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn voiding_an_invoice_makes_it_refuse_send_and_pay() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, voided) = post_json(
            &app,
            "/api/invoices/1252/void",
            &token,
            &serde_json::json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{voided}");
        assert_eq!(voided["status"], "void");
        assert!(voided["voidedAt"].as_str().is_some(), "{voided}");
        for flag in ["canEdit", "canSend", "canVoid", "canPay", "canDelete"] {
            assert_eq!(voided[flag], false, "{flag} after a void: {voided}");
        }

        let (status, body) = post_json(
            &app,
            "/api/invoices/1252/pay",
            &token,
            &serde_json::json!({ "amount": 100.0, "date": "2026-03-20" }),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "void");
    }

    /// Stripe refusing a deactivation the way a wrong key does.
    struct DeadGw;
    impl PaymentGateway for DeadGw {
        fn create_payment_link(&self, _i: &Invoice, _c: &Client) -> NigelResult<PaymentLink> {
            unreachable!("void creates nothing")
        }
        fn paid_sessions(&self, _id: &str) -> NigelResult<Vec<PaidSession>> {
            Ok(vec![])
        }
        fn deactivate_payment_link(&self, _id: &str) -> NigelResult<()> {
            Err(NigelError::Other(
                "stripe 401: Invalid API Key provided".into(),
            ))
        }
    }

    fn pay_request(amount: f64) -> PayRequest {
        PayRequest {
            amount: Some(amount),
            date: AS_OF.to_string(),
            method: "other".to_string(),
        }
    }

    /// The gate is the whole point of `with_conn_api`, and a value read before
    /// it belongs to a database this request may no longer be serving.
    ///
    /// A data-directory switch holds `db_gate` for writing. If `pay` resolved
    /// the data directory before waiting on the read side, a switch landing in
    /// that window would record the payment in the **new** database while the
    /// republish loaded its template — and its bucket — from the **old**
    /// directory, and publish a wrongly branded page to R2 without a word.
    ///
    /// The switch is simulated exactly as it happens: the write guard is held,
    /// the path is rebound under it, and the guard is dropped. The second data
    /// directory carries a broken invoice template, so the warning names which
    /// directory the republish actually read.
    #[tokio::test]
    async fn pay_reads_its_config_and_data_dir_under_the_db_gate() {
        let _config = TempConfig::new();
        let (_dir_a, db_a) = seeded_db();
        let (_dir_b, db_b) = seeded_db();

        // The tell: only the second directory has a template, and it is broken.
        let template = crate::invoicing::render_html::template_path(db_b.parent().unwrap());
        std::fs::create_dir_all(template.parent().unwrap()).expect("templates dir");
        std::fs::write(
            &template,
            "<p>{{NUMBER}} {{CLIENT}} {{ROWS}} {{TOTAL}} {{TOTL}}</p>",
        )
        .expect("write template");

        let token = crate::server::auth::generate_token();
        let state = AppState::new(db_a.clone(), token.clone());
        let app = crate::server::build_router(state.clone());

        let gate = state.db_gate.clone().write_owned().await;
        let request = tokio::spawn({
            let app = app.clone();
            let token = token.clone();
            async move {
                post_json(
                    &app,
                    "/api/invoices/1251/pay",
                    &token,
                    &json!({ "amount": 100.0, "date": AS_OF, "method": "other" }),
                )
                .await
            }
        });

        // Long enough for the handler to reach the gate and block there; the
        // assertion does not depend on the sleep, only the red half does.
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        state.set_db_path(db_b.clone());
        drop(gate);

        let (status, body) = request.await.expect("the request finishes");
        assert_eq!(status, StatusCode::OK, "{body}");
        let warnings = body["republishWarnings"]
            .as_array()
            .expect("the broken template warns");
        assert!(
            warnings[0].as_str().unwrap().contains("{{TOTL}}"),
            "the republish read the directory the switch bound, not the one \
             resolved before the wait: {body}"
        );
    }

    /// 1251 is the seeded sent invoice: published, with a live payment link. A
    /// payment against it puts a corrected page back where the client is
    /// looking.
    #[test]
    fn paying_a_published_invoice_republishes_its_page() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let publisher = FakePub::default();

        let result = pay_with(
            &conn,
            1251,
            &pay_request(100.0),
            Some(&publisher),
            &InvoicingConfig::default(),
            _dir.path(),
            AS_OF,
        )
        .expect("the payment goes through");

        let json = serde_json::to_value(&result).expect("serializes");
        assert_eq!(json["paid"], 100.0, "{json}");
        assert!(
            json.get("republishWarnings").is_none(),
            "nothing to warn about: {json}"
        );
        // With the `pdf` feature both artifacts go back; without it the page
        // is corrected and the attachment the client was sent is left alone.
        #[cfg(feature = "pdf")]
        assert_eq!(publisher.pairs.borrow().len(), 1, "the page and the PDF");
        #[cfg(not(feature = "pdf"))]
        assert_eq!(publisher.pages.borrow().len(), 1, "the page alone");
    }

    #[test]
    fn a_failed_republish_is_still_a_200_carrying_the_payment() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);

        let result = pay_with(
            &conn,
            1251,
            &pay_request(100.0),
            Some(&ForbiddenPub),
            &InvoicingConfig::default(),
            _dir.path(),
            AS_OF,
        )
        .expect("a failed republish is not a failed payment");

        let json = serde_json::to_value(&result).expect("serializes");
        assert_eq!(json["paid"], 100.0, "the money is recorded: {json}");
        let warnings = json["republishWarnings"].as_array().expect("warnings");
        assert_eq!(warnings.len(), 1, "{json}");
        assert!(
            warnings[0]
                .as_str()
                .unwrap()
                .contains("SignatureDoesNotMatch"),
            "the upstream's own words: {json}"
        );
    }

    /// 1252 is the seeded draft: nothing was ever published, so there is no
    /// page to correct and nothing to say about one.
    #[test]
    fn paying_an_unpublished_invoice_carries_no_warnings_field() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let publisher = FakePub::default();

        let result = pay_with(
            &conn,
            1252,
            &pay_request(10.0),
            Some(&publisher),
            &InvoicingConfig::default(),
            _dir.path(),
            AS_OF,
        )
        .expect("the payment goes through");

        let json = serde_json::to_value(&result).expect("serializes");
        assert!(json.get("republishWarnings").is_none(), "{json}");
        assert!(
            publisher.pages.borrow().is_empty() && publisher.pairs.borrow().is_empty(),
            "nothing was uploaded"
        );
    }

    /// Nothing configured: the payment lands and the operator is told the page
    /// they published is now out of date.
    #[test]
    fn paying_a_published_invoice_with_no_publisher_warns() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);

        let result = pay_with(
            &conn,
            1251,
            &pay_request(100.0),
            None::<&FakePub>,
            &InvoicingConfig::default(),
            _dir.path(),
            AS_OF,
        )
        .expect("the payment lands");

        let json = serde_json::to_value(&result).expect("serializes");
        assert_eq!(json["paid"], 100.0);
        let warnings = json["republishWarnings"].as_array().expect("warnings");
        assert!(
            warnings[0].as_str().unwrap().contains("old balance"),
            "{json}"
        );
    }

    fn no_mailer() -> std::result::Result<&'static RecordingMail, &'static Unavailable> {
        static NONE: Unavailable = Unavailable {
            service: "Mailgun",
            keys: crate::invoicing::wiring::DOCUMENT_MAILER_KEYS,
            state: crate::invoicing::gateway::UnavailableState::NotConfigured,
        };
        Err(&NONE)
    }

    #[derive(Default)]
    struct RecordingMail {
        sent: std::cell::RefCell<Vec<(String, Vec<String>, String)>>,
    }
    impl Mailer for RecordingMail {
        fn send(
            &self,
            mail: &crate::invoicing::gateway::OutgoingMail<'_>,
        ) -> crate::error::Result<()> {
            self.sent.borrow_mut().push((
                mail.to.to_string(),
                mail.cc.to_vec(),
                mail.text.to_string(),
            ));
            Ok(())
        }
    }

    #[test]
    fn a_void_emails_the_client_and_answers_who_was_emailed() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let mail = RecordingMail::default();
        let request = CancelRequest {
            email: Some(true),
            note: Some("A corrected invoice will follow.".into()),
            ..CancelRequest::default()
        };
        let result = void_with(
            &conn,
            1251,
            AS_OF,
            Some(&FakeGw::default()),
            Some(&FakePub::default()),
            &request,
            Ok(&mail),
        )
        .expect("voids");
        let json = serde_json::to_value(&result).expect("serializes");
        let emailed = json["emails"]["emailed"].as_array().expect("emailed");
        assert!(!emailed.is_empty(), "{json}");
        assert_eq!(emailed[0]["role"], "to", "{json}");
        assert_eq!(json["emails"]["notEmailed"], serde_json::json!([]));
        let sent = mail.sent.borrow();
        assert_eq!(sent.len(), 1);
        assert!(
            sent[0]
                .2
                .contains("has been canceled. Nothing is owed on it."),
            "{}",
            sent[0].2
        );
        assert!(
            sent[0].2.contains("The payment link has been turned off."),
            "{}",
            sent[0].2
        );
        assert!(
            sent[0].2.contains("\n\nA corrected invoice will follow."),
            "{}",
            sent[0].2
        );
        assert!(
            sent[0].2.starts_with("Hi,\n\nInvoice #"),
            "a contact with no name is greeted without one: {}",
            sent[0].2
        );
    }

    #[test]
    fn an_api_void_stripe_could_not_check_never_says_nothing_is_owed() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let mail = RecordingMail::default();
        let result = void_with(
            &conn,
            1251,
            AS_OF,
            None::<&FakeGw>,
            Some(&FakePub::default()),
            &CancelRequest {
                email: Some(true),
                ..CancelRequest::default()
            },
            Ok(&mail),
        )
        .expect("voids");
        let text = &mail.sent.borrow()[0].2;
        assert!(!text.contains("Nothing is owed"), "{text}");
        assert!(
            text.contains(crate::invoicing::client_emails::PAYMENTS_UNCHECKED_LINE),
            "{text}"
        );
        assert!(
            result
                .teardown_warnings
                .iter()
                .any(|w| w.starts_with("Stripe could not be checked")),
            "{:?}",
            result.teardown_warnings
        );
    }

    #[test]
    fn a_payment_the_api_void_finds_is_followed_and_the_void_refused() {
        struct PaidGw;
        impl PaymentGateway for PaidGw {
            fn create_payment_link(&self, _i: &Invoice, _c: &Client) -> NigelResult<PaymentLink> {
                unreachable!()
            }
            fn paid_sessions(&self, _id: &str) -> NigelResult<Vec<PaidSession>> {
                Ok(vec![PaidSession {
                    session_id: "cs_paid".into(),
                    amount: 1850.0,
                    paid_at: None,
                }])
            }
            fn deactivate_payment_link(&self, _id: &str) -> NigelResult<()> {
                unreachable!("a paid invoice is not voided")
            }
        }
        struct DownPub;
        impl AssetPublisher for DownPub {
            fn publish(&self, _t: &str, _h: &[u8], _p: &[u8]) -> NigelResult<String> {
                Err(crate::error::NigelError::Other("r2 down".into()))
            }
            fn publish_page(&self, _t: &str, _h: &[u8]) -> NigelResult<String> {
                Err(crate::error::NigelError::Other("r2 down".into()))
            }
            fn public_base(&self) -> &str {
                "https://billing.example.test/i"
            }
            fn publish_logo(&self, _b: &[u8], _m: &str) -> NigelResult<String> {
                Err(crate::error::NigelError::Other("r2 down".into()))
            }
        }
        let pending = |conn: &rusqlite::Connection| -> i64 {
            conn.query_row(
                "SELECT COUNT(*) FROM operator_notices WHERE outcome IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        let request = CancelRequest {
            email: Some(true),
            ..CancelRequest::default()
        };

        let _config = TempConfig::new();
        let (dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let mail = RecordingMail::default();
        let publisher = FakePub::default();
        let config = crate::settings::invoicing_config();
        let before = publisher.pages.borrow().len() + publisher.pairs.borrow().len();
        let Err(err) = super::void_in_app(
            &conn,
            1251,
            AS_OF,
            Some(&PaidGw),
            Some(&publisher),
            &request,
            Ok(&mail),
            &config,
            dir.path(),
        ) else {
            panic!("a paid invoice is not voided")
        };
        let err = format!("{err:?}");
        assert!(err.contains("has_payments"), "{err}");
        assert!(
            publisher.pages.borrow().len() + publisher.pairs.borrow().len() > before,
            "the client's page is republished now it is paid"
        );
        assert_eq!(pending(&conn), 0, "the payment notice is delivered");
        assert!(mail.sent.borrow().is_empty());
        assert_eq!(find_invoice(&conn, 1251).unwrap().status, "paid");

        let (dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let Err(err) = super::void_in_app(
            &conn,
            1251,
            AS_OF,
            Some(&PaidGw),
            Some(&DownPub),
            &request,
            Ok(&mail),
            &config,
            dir.path(),
        ) else {
            panic!("a paid invoice is not voided")
        };
        let err = format!("{err:?}");
        assert!(err.contains("\"warnings\""), "{err}");
        assert!(
            err.contains("r2 down"),
            "the page left unrepublished is said: {err}"
        );
    }

    #[test]
    fn a_void_shown_nobody_refuses_once_there_is_somebody() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let invoice = find_invoice(&conn, 1251).unwrap();
        crate::invoicing::sent_to::record_sent_to(
            &conn,
            invoice.id,
            invoice.published_at.as_deref().unwrap(),
            &[crate::invoicing::sent_to::SentTo {
                role: crate::invoicing::sent_to::SentRole::To,
                name: None,
                email: "surprise@acme.test".into(),
            }],
        )
        .unwrap();
        let mail = RecordingMail::default();
        let request = CancelRequest::from_body(br#"{"expected":[]}"#).unwrap();
        let Err(err) = void_1251(&conn, &request, &mail) else {
            panic!("refused")
        };
        let err = format!("{err:?}");
        assert!(err.contains("cancel_recipients_changed"), "{err}");
        assert!(err.contains("surprise@acme.test"), "{err}");
        assert!(mail.sent.borrow().is_empty());
        assert_eq!(find_invoice(&conn, 1251).unwrap().voided_at, None);
    }

    fn void_1251(
        conn: &rusqlite::Connection,
        request: &CancelRequest,
        mail: &RecordingMail,
    ) -> crate::server::error::ApiResult<super::VoidResult> {
        void_with(
            conn,
            1251,
            AS_OF,
            Some(&FakeGw::default()),
            Some(&FakePub::default()),
            request,
            Ok(mail),
        )
    }

    #[test]
    fn a_void_message_replaces_the_opening_and_an_empty_one_drops_it() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let mail = RecordingMail::default();
        let request = CancelRequest {
            email: Some(true),
            message: Some("Dear ${fullName},".into()),
            ..CancelRequest::default()
        };
        void_1251(&conn, &request, &mail).expect("voids");
        let text = &mail.sent.borrow()[0].2;
        assert!(text.starts_with("Dear "), "{text}");
        assert!(!text.starts_with("Dear ${"), "{text}");

        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let mail = RecordingMail::default();
        let request = CancelRequest {
            email: Some(true),
            message: Some(String::new()),
            ..CancelRequest::default()
        };
        void_1251(&conn, &request, &mail).expect("voids");
        let text = &mail.sent.borrow()[0].2;
        assert!(text.starts_with("Invoice #1251"), "{text}");
    }

    #[test]
    fn a_guessed_list_nobody_was_shown_is_not_emailed_and_nothing_is_voided() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let mail = RecordingMail::default();
        let Err(err) = void_1251(&conn, &CancelRequest::default(), &mail) else {
            panic!("refused")
        };
        let err = format!("{err:?}");
        assert!(err.contains("void_audience_guessed"), "{err}");
        assert!(err.contains("\\\"email\\\": true"), "{err}");
        assert!(mail.sent.borrow().is_empty());
        assert_eq!(find_invoice(&conn, 1251).unwrap().voided_at, None);
    }

    #[test]
    fn a_list_that_changed_since_it_was_shown_refuses_before_anything_is_voided() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let mail = RecordingMail::default();
        let request = CancelRequest {
            email: Some(true),
            expected: Some(vec!["someone-else@acme.test".into()]),
            ..CancelRequest::default()
        };
        let Err(err) = void_1251(&conn, &request, &mail) else {
            panic!("refused")
        };
        let err = format!("{err:?}");
        assert!(err.contains("cancel_recipients_changed"), "{err}");
        assert!(err.contains("changed after it was shown"), "{err}");
        assert!(mail.sent.borrow().is_empty());
        assert_eq!(find_invoice(&conn, 1251).unwrap().voided_at, None);
    }

    #[test]
    fn a_void_asked_not_to_email_sends_nothing_and_says_so() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let mail = RecordingMail::default();
        let request = CancelRequest {
            email: Some(false),
            ..CancelRequest::default()
        };
        let result = void_with(
            &conn,
            1251,
            AS_OF,
            Some(&FakeGw::default()),
            Some(&FakePub::default()),
            &request,
            Ok(&mail),
        )
        .expect("voids");
        let json = serde_json::to_value(&result).expect("serializes");
        assert_eq!(json["emails"]["skipped"], true, "{json}");
        assert!(mail.sent.borrow().is_empty());
    }

    #[test]
    fn a_bad_note_is_refused_before_the_invoice_is_voided() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let request = CancelRequest {
            note: Some("x".repeat(crate::invoicing::cancellation::CANCEL_NOTE_MAX_CHARS + 1)),
            ..CancelRequest::default()
        };
        assert!(void_with(
            &conn,
            1251,
            AS_OF,
            Some(&FakeGw::default()),
            Some(&FakePub::default()),
            &request,
            no_mailer(),
        )
        .is_err());
        assert_eq!(find_invoice(&conn, 1251).unwrap().voided_at, None);
    }

    #[tokio::test]
    async fn void_recipients_names_who_would_be_emailed_and_marks_a_guess() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);
        let (status, sent) = get_json(&app, "/api/invoices/1251/void-recipients", &token).await;
        assert_eq!(status, StatusCode::OK, "{sent}");
        assert!(!sent["recipients"].as_array().unwrap().is_empty(), "{sent}");
        assert_eq!(sent["guessed"], true, "no send was recorded: {sent}");
        assert!(
            sent["notice"].as_str().unwrap().contains("no record"),
            "{sent}"
        );

        assert_eq!(sent["opening"], "Hi <their first name>,", "{sent}");
        assert!(
            sent["cautions"][0]
                .as_str()
                .unwrap_or_default()
                .starts_with("Stripe could not be checked for a payment"),
            "no stripe_secret_key is configured, so the dialog warns: {sent}"
        );

        let (status, draft) = get_json(&app, "/api/invoices/1252/void-recipients", &token).await;
        assert_eq!(status, StatusCode::OK, "{draft}");
        assert_eq!(draft["recipients"], serde_json::json!([]), "{draft}");
        assert_eq!(draft["guessed"], false);
        assert_eq!(
            draft["nobody"], "Nobody will be emailed: it was never sent.",
            "{draft}"
        );
    }

    /// 1251 is the seeded sent invoice: published, with a live payment link.
    #[test]
    fn voiding_a_sent_invoice_deactivates_its_link_and_republishes_its_page() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let gateway = FakeGw::default();
        let publisher = FakePub::default();

        let result = void_with(
            &conn,
            1251,
            AS_OF,
            Some(&gateway),
            Some(&publisher),
            &CancelRequest {
                email: Some(true),
                ..CancelRequest::default()
            },
            no_mailer(),
        )
        .expect("the void goes through");

        assert_eq!(
            *gateway.deactivated.borrow(),
            vec!["plink_seed_1251".to_string()]
        );
        let pages = publisher.pages.borrow();
        assert_eq!(pages.len(), 1, "index.html, once");
        assert!(pages[0].contains("voided"), "{}", pages[0]);
        assert!(pages[0].contains("#1251"), "{}", pages[0]);

        let json = serde_json::to_value(&result).expect("serializes");
        assert_eq!(json["status"], "void");
        assert!(json.get("paymentLinkUrl").is_none(), "{json}");
        assert!(json.get("teardownWarnings").is_none(), "{json}");
    }

    /// AC #2 over HTTP: the request succeeds, the invoice is void, and the link
    /// a person has to kill by hand rides on the answer.
    #[test]
    fn a_stripe_failure_still_voids_and_answers_the_link_for_manual_cleanup() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let publisher = FakePub::default();

        let result = void_with(
            &conn,
            1251,
            AS_OF,
            Some(&DeadGw),
            Some(&publisher),
            &CancelRequest {
                email: Some(true),
                ..CancelRequest::default()
            },
            no_mailer(),
        )
        .expect("a failed teardown is not a failed void");

        let json = serde_json::to_value(&result).expect("serializes");
        assert_eq!(json["status"], "void");
        assert_eq!(
            json["paymentLinkUrl"],
            "https://buy.stripe.com/test_seed_1251"
        );
        let warnings = json["teardownWarnings"].as_array().expect("warnings");
        assert_eq!(warnings.len(), 1, "{json}");
        assert!(
            warnings[0].as_str().unwrap().contains("Invalid API Key"),
            "the upstream's own words: {json}"
        );
        // The page half still ran.
        assert_eq!(publisher.pages.borrow().len(), 1);
    }

    /// An installation with no invoicing keys voids exactly as it always did,
    /// and is told what stayed live rather than refused.
    #[test]
    fn an_unconfigured_void_answers_warnings_instead_of_failing() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);

        let result = void_with(
            &conn,
            1251,
            AS_OF,
            None::<&FakeGw>,
            None::<&FakePub>,
            &CancelRequest {
                email: Some(true),
                ..CancelRequest::default()
            },
            no_mailer(),
        )
        .expect("voids with nothing configured");

        let json = serde_json::to_value(&result).expect("serializes");
        assert_eq!(json["status"], "void");
        assert_eq!(
            json["paymentLinkUrl"],
            "https://buy.stripe.com/test_seed_1251"
        );
        let warnings = json["teardownWarnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 3, "{json}");
        assert!(
            warnings[2]
                .as_str()
                .unwrap()
                .starts_with("Stripe could not be checked for a payment"),
            "{json}"
        );
    }

    #[tokio::test]
    async fn a_refused_void_reaches_neither_stripe_nor_r2() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let gateway = FakeGw::default();
        let publisher = FakePub::default();

        // 1248 is paid in full, so the data layer's guard refuses it.
        let err = void_with(
            &conn,
            1248,
            AS_OF,
            Some(&gateway),
            Some(&publisher),
            &CancelRequest {
                email: Some(true),
                ..CancelRequest::default()
            },
            no_mailer(),
        )
        .expect_err("a paid invoice cannot be voided");

        assert!(gateway.deactivated.borrow().is_empty());
        assert!(publisher.pages.borrow().is_empty());
        let (status, json) = error_json(err).await;
        assert_eq!(status, StatusCode::CONFLICT, "{json}");
        assert_eq!(json["error"]["details"]["reason"], "has_payments");
    }

    #[tokio::test]
    async fn voiding_a_void_invoice_is_a_409_already_void() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, body) = post_json(
            &app,
            "/api/invoices/1247/void",
            &token,
            &serde_json::json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "already_void");
    }

    #[tokio::test]
    async fn voiding_a_paid_invoice_is_a_409_carrying_paid_and_total() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, body) = post_json(
            &app,
            "/api/invoices/1248/void",
            &token,
            &serde_json::json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "has_payments");
        assert_eq!(body["error"]["details"]["paid"], 4000.0);
        assert_eq!(body["error"]["details"]["total"], 4000.0);
    }

    #[tokio::test]
    async fn voiding_an_unknown_invoice_is_a_404_with_a_reason() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        for (uri, request) in [
            (
                "/api/invoices/9999/void",
                serde_json::json!({ "email": false }),
            ),
            (
                "/api/invoices/9999/pay",
                serde_json::json!({ "date": "2026-03-20" }),
            ),
        ] {
            let (status, body) = post_json(&app, uri, &token, &request).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}: {body}");
            assert_eq!(body["error"]["details"]["reason"], "invoice_not_found");
        }
    }

    #[tokio::test]
    async fn a_payment_defaults_to_the_whole_outstanding_balance() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        // 1250: 3,200 total, 2,000 already paid.
        let (status, paid) = post_json(
            &app,
            "/api/invoices/1250/pay",
            &token,
            &serde_json::json!({ "date": "2026-03-14" }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{paid}");
        assert_eq!(paid["paid"], 3200.0);
        assert_eq!(paid["balance"], 0.0);
        assert_eq!(paid["status"], "paid");
        assert_eq!(paid["canPay"], false);

        let payments = paid["payments"].as_array().expect("payments");
        assert_eq!(payments.len(), 2);
        assert_eq!(payments[1]["amount"], 1200.0);
        assert_eq!(payments[1]["method"], "direct_deposit", "the default");
        assert_eq!(payments[1]["paidDate"], "2026-03-14");
    }

    fn notices(db_path: &std::path::Path) -> Vec<(String, Option<String>)> {
        let conn = crate::db::get_connection(db_path).unwrap();
        let mut stmt = conn
            .prepare("SELECT kind, outcome FROM operator_notices ORDER BY id")
            .unwrap();
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        rows
    }

    /// A settings.json someone left a typo in.
    fn break_settings() {
        std::fs::write(
            crate::settings::config_dir().join("settings.json"),
            r#"{"reminder_offsets": [-3, 1,],}"#,
        )
        .expect("write settings");
    }

    #[tokio::test]
    async fn an_unreadable_settings_file_still_gives_the_detail_with_a_warning() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);
        break_settings();

        let body = ok_json(&app, "/api/invoices/1251?asOf=2026-04-01", &token).await;

        let warning = body["remindersWarning"].as_str().expect("a warning");
        assert!(warning.contains("settings.json"), "{warning}");
        assert_eq!(body["number"], 1251, "{body}");
    }

    #[tokio::test]
    async fn a_payment_with_an_unreadable_settings_file_succeeds_after_its_write() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);
        break_settings();

        let (status, paid) = post_json(
            &app,
            "/api/invoices/1250/pay",
            &token,
            &serde_json::json!({ "date": "2026-03-14" }),
        )
        .await;

        assert_eq!(status, StatusCode::OK, "{paid}");
        assert_eq!(paid["status"], "paid", "{paid}");
        assert!(paid["remindersWarning"].is_string(), "{paid}");
    }

    #[tokio::test]
    async fn a_payment_with_an_unreadable_saved_cadence_succeeds_after_its_write() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);
        let conn = crate::db::open_connection(&db_path, None).expect("conn");
        crate::db::set_metadata(&conn, "reminder_cadence", "{not json").expect("break it");

        let (status, paid) = post_json(
            &app,
            "/api/invoices/1250/pay",
            &token,
            &serde_json::json!({ "date": "2026-03-14" }),
        )
        .await;

        assert_eq!(status, StatusCode::OK, "{paid}");
        assert_eq!(paid["status"], "paid", "{paid}");
        let warning = paid["remindersWarning"].as_str().expect("a warning");
        assert!(warning.contains("save one to replace it"), "{warning}");
    }

    #[tokio::test]
    async fn a_payment_over_the_api_queues_one_notice_and_with_no_recipient_sends_none() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let before = notices(&db_path).len();
        let (app, token) = app_for(&db_path);
        let (status, paid) = post_json(
            &app,
            "/api/invoices/1250/pay",
            &token,
            &serde_json::json!({ "date": "2026-03-14" }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{paid}");
        assert!(paid.get("noticeWarnings").is_none(), "{paid}");
        let after = notices(&db_path);
        assert_eq!(after.len(), before + 1);
        assert_eq!(
            after.last().unwrap(),
            &("invoice_payment".to_string(), Some("skipped".to_string()))
        );
    }

    #[tokio::test]
    async fn a_payment_over_the_api_with_a_recipient_and_no_mailgun_warns_and_keeps_it_queued() {
        let _config = TempConfig::new();
        crate::settings::save_settings(&crate::settings::Settings {
            notify_email: Some("owner@example.test".into()),
            ..crate::settings::load_settings()
        })
        .unwrap();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);
        let (status, paid) = post_json(
            &app,
            "/api/invoices/1250/pay",
            &token,
            &serde_json::json!({ "date": "2026-03-14" }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{paid}");
        assert_eq!(paid["status"], "paid", "the payment stands");
        let warning = paid["noticeWarnings"][0].as_str().expect("a warning");
        assert!(warning.contains("mailgun_api_key"), "{warning}");
        assert_eq!(
            notices(&db_path).last().unwrap(),
            &("invoice_payment".to_string(), None)
        );
    }

    #[tokio::test]
    async fn a_partial_payment_leaves_a_balance_and_a_full_one_settles_it() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        // 1251: 1,850 outstanding, due a month before whatever day this runs
        // on, so a part-paid 1251 reads `overdue` rather than `partial`. That
        // is the read this branch exists to make true, and the POST answers on
        // the server's own day.
        let lapsed = (chrono::Local::now() - chrono::Duration::days(30))
            .format("%Y-%m-%d")
            .to_string();
        crate::db::get_connection(&db_path)
            .expect("open the seeded book")
            .execute(
                "UPDATE invoices SET due_date = ?1 WHERE number = 1251",
                rusqlite::params![lapsed],
            )
            .expect("lapse 1251");
        let (app, token) = app_for(&db_path);

        let (status, partial) = post_json(
            &app,
            "/api/invoices/1251/pay",
            &token,
            &serde_json::json!({ "amount": 500.0, "date": "2026-03-14", "method": "ach" }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{partial}");
        assert_eq!(partial["status"], "overdue");
        assert_eq!(partial["paid"], 500.0);
        assert_eq!(partial["balance"], 1350.0);
        assert_eq!(partial["payments"][0]["method"], "ach");

        let (_, settled) = post_json(
            &app,
            "/api/invoices/1251/pay",
            &token,
            &serde_json::json!({ "amount": 1350.0, "date": "2026-03-15" }),
        )
        .await;
        assert_eq!(settled["status"], "paid");
        assert_eq!(settled["balance"], 0.0);
    }

    #[tokio::test]
    async fn paying_with_nothing_outstanding_is_a_409_no_balance() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, body) = post_json(
            &app,
            "/api/invoices/1248/pay",
            &token,
            &serde_json::json!({ "date": "2026-03-14" }),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "no_balance");
        assert_eq!(body["error"]["details"]["total"], 4000.0);
        assert_eq!(body["error"]["details"]["paid"], 4000.0);
        assert!(
            body["error"]["message"]
                .as_str()
                .unwrap()
                .contains("no outstanding balance"),
            "{body}"
        );
    }

    /// Not a rusqlite CHECK violation surfacing as a 500.
    #[tokio::test]
    async fn an_unknown_payment_method_is_a_400_naming_the_legal_set() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, body) = post_json(
            &app,
            "/api/invoices/1251/pay",
            &token,
            &serde_json::json!({ "date": "2026-03-14", "method": "bitcoin" }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let message = body["error"]["message"].as_str().unwrap();
        for method in crate::invoicing::invoices::PAYMENT_METHODS {
            assert!(message.contains(method), "{method} missing from {message}");
        }
    }

    #[tokio::test]
    async fn a_bad_payment_amount_or_date_is_a_400() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let cases = [
            serde_json::json!({ "amount": -5.0, "date": "2026-03-14" }),
            serde_json::json!({ "amount": 0.0, "date": "2026-03-14" }),
            serde_json::json!({ "date": "2026-3-14" }),
            serde_json::json!({ "date": "March" }),
        ];

        for body in cases {
            let (status, json) = post_json(&app, "/api/invoices/1251/pay", &token, &body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {json}");
        }

        // An amount that overflows an f64: `payment_amount`'s NaN rejection is
        // a negated positive test for exactly this, since a non-finite row
        // poisons every later SUM.
        let (status, json) = send(
            &app,
            session_request(
                "POST",
                "/api/invoices/1251/pay",
                &token,
                Some(r#"{"amount":1e400,"date":"2026-03-14"}"#),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{json}");

        // None of them recorded anything.
        let invoice = ok_json(&app, "/api/invoices/1251", &token).await;
        assert_eq!(invoice["paid"], 0.0);
    }

    /// A due-date patch can flip a derived status, so a body that echoed only
    /// the field that was sent would be showing the old one.
    #[tokio::test]
    async fn every_invoice_write_answers_with_the_whole_detail() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let writes: [(&str, serde_json::Value); 3] = [
            (
                "/api/invoices/1252",
                serde_json::json!({ "notes": "Deposit only" }),
            ),
            (
                "/api/invoices/1251/pay",
                serde_json::json!({ "date": AS_OF }),
            ),
            ("/api/invoices/1252/void", serde_json::json!({})),
        ];

        for (uri, body) in writes {
            let (status, json) = if uri.ends_with("1252") {
                patch_json(&app, uri, &token, &body).await
            } else {
                post_json(&app, uri, &token, &body).await
            };
            assert_eq!(status, StatusCode::OK, "{uri}: {json}");
            for key in [
                "number",
                "status",
                "client",
                "items",
                "payments",
                "paid",
                "balance",
                "publicUrl",
                "canEdit",
                "canSend",
                "canVoid",
                "canPay",
                "canDelete",
            ] {
                assert!(
                    json.get(key).is_some(),
                    "{uri} answered without {key}: {json}"
                );
            }
            assert!(
                json.get("token").is_none(),
                "{uri} leaked the token: {json}"
            );
        }
    }

    // -----------------------------------------------------------------------
    // Preview
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn the_preview_route_answers_html_with_a_sandbox_csp() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let response = get_response(&app, "/api/invoices/1248/preview", &token).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(content_type(&response), "text/html; charset=utf-8");
        assert_eq!(
            header_str(&response, axum::http::header::CONTENT_SECURITY_POLICY),
            "sandbox"
        );
        assert_eq!(
            header_str(&response, axum::http::header::X_CONTENT_TYPE_OPTIONS),
            "nosniff"
        );

        let body = body_string(response).await;
        assert!(body.contains("1248"), "{body}");
        assert!(body.contains("Northwind Traders"), "{body}");
    }

    #[tokio::test]
    async fn a_draft_previews_with_a_placeholder_pay_button() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        // 1252 is the draft: no Stripe link, and the route takes no gateway,
        // which is what makes "no network call" structural rather than asserted.
        let body =
            body_string(get_response(&app, "/api/invoices/1252/preview", &token).await).await;
        assert!(!body.contains("buy.stripe.com"), "{body}");
        assert!(body.contains("Brand refresh"), "{body}");
    }

    #[tokio::test]
    async fn a_published_invoice_previews_with_its_real_pay_link() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let body =
            body_string(get_response(&app, "/api/invoices/1251/preview", &token).await).await;
        assert!(
            body.contains("https://buy.stripe.com/test_seed_1251"),
            "{body}"
        );
    }

    /// 68.2's second acceptance criterion: preview needs no invoicing config.
    #[tokio::test]
    async fn preview_works_with_no_invoicing_config_set() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let response = get_response(&app, "/api/invoices/1250/preview", &token).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = body_string(response).await;
        // A whole page, not a 500 and not a half-rendered one. The stock page
        // asks nothing of the invoicing configuration: payment instructions are
        // the operator's own text and are simply absent when unset.
        assert!(body.contains("<title>Invoice 1250</title>"), "{body}");
        assert!(body.contains("Invoice ID"), "{body}");
        assert!(!body.contains("{{"), "no unexpanded placeholder: {body}");
        assert!(!body.contains("Payment"), "nothing configured: {body}");
    }

    /// A byte route still answers its failures as JSON — the `exports.rs`
    /// property, restated here because it is easy to lose on a document route.
    #[tokio::test]
    async fn previewing_an_unknown_invoice_is_a_404_in_the_envelope() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        for uri in PREVIEW_ROUTES
            .iter()
            .filter(|route| route.starts_with("/api/invoices/"))
            .map(|route| route.replace("1248", "9999"))
        {
            let (status, body) = get_json(&app, &uri, &token).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}: {body}");
            assert_eq!(body["error"]["details"]["reason"], "invoice_not_found");
        }
    }

    /// The override is validated when it is loaded, so a typo is a 400 naming
    /// the file rather than a stock page nobody approved.
    #[tokio::test]
    async fn a_broken_template_is_a_400_naming_the_path() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let data_dir = db_path.parent().unwrap();
        let templates = data_dir.join("templates");
        std::fs::create_dir_all(&templates).expect("templates dir");
        std::fs::write(templates.join("invoice.html"), "<p>{{NOPE}}</p>").expect("template");

        let (app, token) = app_for(&db_path);
        let (status, body) = get_json(&app, "/api/invoices/1248/preview", &token).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body["error"]["message"]
                .as_str()
                .unwrap()
                .contains("invoice.html"),
            "{body}"
        );
    }

    #[cfg(feature = "pdf")]
    #[tokio::test]
    async fn preview_pdf_answers_bytes_with_the_feature() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let response = get_response(&app, "/api/invoices/1248/preview.pdf", &token).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(content_type(&response), "application/pdf");
        assert_eq!(
            header_str(&response, axum::http::header::CONTENT_DISPOSITION),
            "attachment; filename=\"invoice-1248.pdf\""
        );
        let bytes = body_bytes(response).await;
        assert!(bytes.starts_with(b"%PDF"), "not a PDF");
    }

    #[cfg(not(feature = "pdf"))]
    #[tokio::test]
    async fn preview_pdf_is_501_without_the_feature_and_html_still_works() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, body) = get_json(&app, "/api/invoices/1248/preview.pdf", &token).await;
        assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{body}");
        assert_eq!(body["error"]["code"], "feature_disabled");
        assert_eq!(
            body["error"]["message"],
            crate::reports::PDF_DISABLED_MESSAGE
        );

        let html = get_response(&app, "/api/invoices/1248/preview", &token).await;
        assert_eq!(html.status(), StatusCode::OK, "HTML preview still works");
    }

    // -----------------------------------------------------------------------
    // Send and sync
    // -----------------------------------------------------------------------

    // The three seams the fakes go through, taken by name: everything else in
    // this module is exercised over HTTP.
    use super::{find_invoice, pay_with, send_with, sync_with, void_with, PayRequest};
    use crate::error::{NigelError, Result as NigelResult};
    use crate::invoicing::gateway::Unavailable;
    use crate::invoicing::gateway::{
        AssetPublisher, Mailer, OutgoingMail, PaidSession, PaymentGateway, PaymentLink,
    };
    use crate::models::{Client, Invoice};
    use crate::server::routes::CancelRequest;
    use std::cell::RefCell;

    #[derive(Default)]
    struct FakeGw {
        create_calls: RefCell<u32>,
        deactivated: RefCell<Vec<String>>,
    }
    impl PaymentGateway for FakeGw {
        fn create_payment_link(&self, _i: &Invoice, _c: &Client) -> NigelResult<PaymentLink> {
            *self.create_calls.borrow_mut() += 1;
            Ok(PaymentLink {
                id: "plink_fake".into(),
                url: "https://buy.stripe.com/fake".into(),
            })
        }
        fn paid_sessions(&self, _id: &str) -> NigelResult<Vec<PaidSession>> {
            Ok(vec![])
        }
        fn deactivate_payment_link(&self, id: &str) -> NigelResult<()> {
            self.deactivated.borrow_mut().push(id.to_string());
            Ok(())
        }
    }

    #[derive(Default)]
    struct FakePub {
        pages: RefCell<Vec<String>>,
        pairs: RefCell<Vec<String>>,
        logos: RefCell<Vec<Vec<u8>>>,
    }
    impl AssetPublisher for FakePub {
        fn publish(&self, token: &str, _h: &[u8], _p: &[u8]) -> NigelResult<String> {
            self.pairs.borrow_mut().push(token.to_string());
            Ok(format!("https://billing.example.test/i/{token}/index.html"))
        }
        fn publish_page(&self, token: &str, html: &[u8]) -> NigelResult<String> {
            self.pages
                .borrow_mut()
                .push(String::from_utf8(html.to_vec()).expect("utf-8"));
            Ok(format!("https://billing.example.test/i/{token}/index.html"))
        }
        fn public_base(&self) -> &str {
            "https://billing.example.test/i"
        }
        fn publish_logo(&self, bytes: &[u8], mime: &str) -> NigelResult<String> {
            self.logos.borrow_mut().push(bytes.to_vec());
            Ok(self.logo_url(bytes, mime))
        }
    }

    /// R2 refusing the way it does when the credentials are wrong.
    struct ForbiddenPub;
    impl AssetPublisher for ForbiddenPub {
        fn publish(&self, _t: &str, _h: &[u8], _p: &[u8]) -> NigelResult<String> {
            Err(NigelError::Other(
                "r2 403: <Error><Code>SignatureDoesNotMatch</Code></Error>".into(),
            ))
        }
        fn publish_page(&self, _t: &str, _h: &[u8]) -> NigelResult<String> {
            Err(NigelError::Other(
                "r2 403: <Error><Code>SignatureDoesNotMatch</Code></Error>".into(),
            ))
        }
        fn public_base(&self) -> &str {
            "https://billing.example.test/i"
        }
        fn publish_logo(&self, _bytes: &[u8], _mime: &str) -> NigelResult<String> {
            Err(NigelError::Other(
                "r2 403: <Error><Code>SignatureDoesNotMatch</Code></Error>".into(),
            ))
        }
    }

    #[derive(Default)]
    struct FakeMail {
        sent: RefCell<u32>,
        bodies: RefCell<Vec<String>>,
    }
    impl Mailer for FakeMail {
        fn send(&self, mail: &OutgoingMail<'_>) -> NigelResult<()> {
            *self.sent.borrow_mut() += 1;
            self.bodies.borrow_mut().push(mail.text.to_string());
            Ok(())
        }
    }

    struct BrokenLinkGw;
    impl PaymentGateway for BrokenLinkGw {
        fn deactivate_payment_link(&self, _id: &str) -> NigelResult<()> {
            unreachable!("deactivation belongs to void, not to this path")
        }
        fn create_payment_link(&self, _i: &Invoice, _c: &Client) -> NigelResult<PaymentLink> {
            unreachable!("no link is created for these invoices")
        }
        fn paid_sessions(&self, id: &str) -> NigelResult<Vec<PaidSession>> {
            Err(NigelError::Other(format!(
                "stripe 404: no such payment link {id}"
            )))
        }
    }

    struct PayingGw;
    impl PaymentGateway for PayingGw {
        fn deactivate_payment_link(&self, _id: &str) -> NigelResult<()> {
            unreachable!("deactivation belongs to void, not to this path")
        }
        fn create_payment_link(&self, _i: &Invoice, _c: &Client) -> NigelResult<PaymentLink> {
            unreachable!("no link is created for these invoices")
        }
        fn paid_sessions(&self, id: &str) -> NigelResult<Vec<PaidSession>> {
            Ok(vec![PaidSession {
                session_id: format!("cs_{id}"),
                amount: 100.0,
                paid_at: None,
            }])
        }
    }

    fn open_db(db_path: &std::path::Path) -> rusqlite::Connection {
        crate::db::open_connection(db_path, None).expect("open db")
    }

    /// Render an `ApiError` the way the router would, so a test asserts on the
    /// wire form rather than on the struct behind it.
    async fn error_json(err: super::ApiError) -> (StatusCode, serde_json::Value) {
        use axum::response::IntoResponse;
        let response = err.into_response();
        let status = response.status();
        (status, json_body(response).await)
    }

    #[tokio::test]
    async fn send_without_confirmation_is_a_400_and_sends_nothing() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        for body in [
            serde_json::json!({}),
            serde_json::json!({ "confirm": false }),
        ] {
            let (status, json) = post_json(&app, "/api/invoices/1252/send", &token, &body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {json}");
            assert_eq!(json["error"]["details"]["reason"], "confirmation_required");
        }

        // Refused before the settings are even read, so nothing was published.
        let invoice = ok_json(&app, "/api/invoices/1252", &token).await;
        assert_eq!(invoice["status"], "draft");
        assert!(invoice["publishedAt"].is_null(), "{invoice}");
    }

    #[tokio::test]
    async fn send_with_no_invoicing_config_is_a_409_naming_the_missing_keys() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, json) = post_json(
            &app,
            "/api/invoices/1252/send",
            &token,
            &serde_json::json!({ "confirm": true }),
        )
        .await;

        assert_eq!(status, StatusCode::CONFLICT, "{json}");
        assert_eq!(json["error"]["details"]["reason"], "send_not_configured");
        assert_eq!(json["error"]["details"]["step"], "config");
        let missing = json["error"]["details"]["missing"]
            .as_array()
            .expect("the missing key names");
        assert_eq!(missing.len(), 9, "{json}");
        assert!(missing.contains(&serde_json::json!("r2_bucket")), "{json}");
        assert!(
            missing.contains(&serde_json::json!("public_base_url")),
            "{json}"
        );
    }

    /// All nine keys set, one of them unusable: the refusal belongs to the
    /// config step, not to a 502 from R2 after the upload was attempted — and
    /// it names the key and the defect without echoing the address.
    #[tokio::test]
    async fn a_send_with_an_unusable_public_base_url_fails_at_config() {
        for (value, defect) in [
            ("books.example.test", "not an absolute http(s) address"),
            (
                "https://books.example.test/i\0\0\0\0",
                "may not contain control characters",
            ),
        ] {
            a_send_with_this_public_base_url_fails_at_config(value, defect).await;
        }
    }

    async fn a_send_with_this_public_base_url_fails_at_config(value: &str, defect: &str) {
        let _config = TempConfig::new();
        let mut settings = crate::settings::load_settings();
        settings.stripe_secret_key = Some("sk_test".into());
        settings.mailgun_api_key = Some("key".into());
        settings.mailgun_domain = Some("mail.example.test".into());
        settings.from_email = Some("billing@mail.example.test".into());
        settings.r2_account_id = Some("acct".into());
        settings.r2_access_key = Some("access".into());
        settings.r2_secret_key = Some("secret".into());
        settings.r2_bucket = Some("billing".into());
        settings.public_base_url = Some(value.into());
        crate::settings::save_settings(&settings).expect("settings");

        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, json) = post_json(
            &app,
            "/api/invoices/1252/send",
            &token,
            &serde_json::json!({ "confirm": true }),
        )
        .await;

        assert!(status.is_client_error(), "{status}: {json}");
        assert_eq!(json["error"]["details"]["step"], "config", "{json}");
        assert_eq!(
            json["error"]["details"]["reason"], "invalid_public_base_url",
            "{json}"
        );
        assert!(
            json["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .contains("public_base_url"),
            "{json}"
        );
        assert!(
            json["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .contains(defect),
            "{json}"
        );
        // The key and the defect, never the value.
        assert!(
            !json.to_string().contains("books.example.test"),
            "the configured value leaked: {json}"
        );

        // Refused at config, so nothing reached Stripe, R2 or Mailgun.
        let invoice = ok_json(&app, "/api/invoices/1252", &token).await;
        assert_eq!(invoice["status"], "draft");
    }

    /// Every key set, one of them carrying a line break: a different refusal
    /// from "you have not set a key", and it must not echo the value.
    #[tokio::test]
    async fn a_display_name_with_a_line_break_is_a_409_naming_the_key() {
        let _config = TempConfig::new();
        crate::settings::save_settings(&crate::settings::Settings {
            stripe_secret_key: Some("sk_test".into()),
            mailgun_api_key: Some("key".into()),
            mailgun_domain: Some("mg.example.test".into()),
            from_email: Some("billing@mg.example.test".into()),
            from_name: Some("Bluepeak\r\nBcc: someone@else.test".into()),
            r2_account_id: Some("acct".into()),
            r2_access_key: Some("ak".into()),
            r2_secret_key: Some("sk".into()),
            r2_bucket: Some("billing".into()),
            public_base_url: Some("https://billing.example.test/i".into()),
            ..crate::settings::Settings::default()
        })
        .expect("settings written");

        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, json) = post_json(
            &app,
            "/api/invoices/1252/send",
            &token,
            &serde_json::json!({ "confirm": true }),
        )
        .await;

        assert_eq!(status, StatusCode::CONFLICT, "{json}");
        assert_eq!(json["error"]["details"]["reason"], "send_misconfigured");
        assert_eq!(json["error"]["details"]["step"], "config");
        let body = json.to_string();
        assert!(body.contains("from_name"), "{body}");
        assert!(!body.contains("someone@else.test"), "{body}");

        // Refused at config, so nothing reached Stripe, R2 or Mailgun.
        let invoice = ok_json(&app, "/api/invoices/1252", &token).await;
        assert_eq!(invoice["status"], "draft");
    }

    /// The same guard on the address itself, which is the one an attacker
    /// controls through `NIGEL_FROM_EMAIL`.
    #[tokio::test]
    async fn a_from_address_with_a_line_break_is_a_409_naming_the_key() {
        let _config = TempConfig::new();
        crate::settings::save_settings(&crate::settings::Settings {
            stripe_secret_key: Some("sk_test".into()),
            mailgun_api_key: Some("key".into()),
            mailgun_domain: Some("mg.example.test".into()),
            from_email: Some("billing@mg.example.test\r\nBcc: attacker@evil.test".into()),
            r2_account_id: Some("acct".into()),
            r2_access_key: Some("ak".into()),
            r2_secret_key: Some("sk".into()),
            r2_bucket: Some("billing".into()),
            public_base_url: Some("https://billing.example.test/i".into()),
            ..crate::settings::Settings::default()
        })
        .expect("settings written");

        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, json) = post_json(
            &app,
            "/api/invoices/1252/send",
            &token,
            &serde_json::json!({ "confirm": true }),
        )
        .await;

        assert_eq!(status, StatusCode::CONFLICT, "{json}");
        assert_eq!(json["error"]["details"]["reason"], "send_misconfigured");
        let body = json.to_string();
        assert!(body.contains("from_email"), "{body}");
        assert!(!body.contains("attacker@evil.test"), "{body}");
    }

    #[tokio::test]
    async fn sync_with_no_stripe_key_is_a_409_naming_it() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, json) =
            post_json(&app, "/api/invoices/sync", &token, &serde_json::json!({})).await;
        assert_eq!(status, StatusCode::CONFLICT, "{json}");
        assert_eq!(json["error"]["details"]["reason"], "send_not_configured");
        assert_eq!(
            json["error"]["details"]["missing"],
            serde_json::json!(["stripe_secret_key"])
        );
    }

    /// Both routes resolve the invoicing settings themselves, and the `NIGEL_*`
    /// environment wins over settings.json in production — so on a machine with
    /// those variables exported, "nothing is configured" would otherwise become
    /// a real Stripe call. `TempConfig` takes the environment out of the
    /// resolution for its lifetime; this is the test that says so.
    #[tokio::test]
    async fn a_configured_environment_cannot_turn_these_tests_into_a_real_send() {
        let _config = TempConfig::new();
        // Safe here: the suite runs on one thread, `#[tokio::test]` is a
        // current-thread runtime, and the variable is removed at the end.
        std::env::set_var("NIGEL_STRIPE_SECRET_KEY", "sk_live_not_a_real_key");

        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, json) =
            post_json(&app, "/api/invoices/sync", &token, &serde_json::json!({})).await;
        assert_eq!(status, StatusCode::CONFLICT, "{json}");
        assert_eq!(json["error"]["details"]["reason"], "send_not_configured");

        let (status, json) = post_json(
            &app,
            "/api/invoices/1252/send",
            &token,
            &serde_json::json!({ "confirm": true }),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{json}");
        assert_eq!(json["error"]["details"]["reason"], "send_not_configured");
        assert_eq!(
            json["error"]["details"]["missing"]
                .as_array()
                .expect("the missing key names")
                .len(),
            9,
            "the exported key was read: {json}"
        );

        std::env::remove_var("NIGEL_STRIPE_SECRET_KEY");
    }

    /// `sync` is a literal beside `{number}`, and would otherwise be read as an
    /// invoice number — which `ApiPath<i64>` refuses with a 400.
    #[tokio::test]
    async fn the_sync_path_is_not_parsed_as_an_invoice_number() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, json) =
            post_json(&app, "/api/invoices/sync", &token, &serde_json::json!({})).await;
        assert_eq!(
            status,
            StatusCode::CONFLICT,
            "reached the sync handler: {json}"
        );
    }

    #[tokio::test]
    async fn sending_a_void_invoice_is_a_409_before_any_network_call() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let gateway = FakeGw::default();
        let mailer = FakeMail::default();

        let err = send_with(
            &conn,
            db_path.parent().unwrap(),
            1247,
            AS_OF,
            "billing@example.test",
            None,
            &gateway,
            &FakePub::default(),
            &mailer,
        )
        .expect_err("a void invoice cannot be sent");

        let (status, json) = error_json(err).await;
        assert_eq!(status, StatusCode::CONFLICT, "{json}");
        assert_eq!(json["error"]["details"]["reason"], "void");
        // The data layer's guard, reached through the traced precheck — which
        // is why it names the step like every other send answer.
        assert_eq!(json["error"]["details"]["step"], "precheck");
        assert_eq!(*gateway.create_calls.borrow(), 0);
        assert_eq!(*mailer.sent.borrow(), 0);
    }

    #[tokio::test]
    async fn sending_to_a_client_with_no_email_is_a_409_naming_the_client() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let gateway = FakeGw::default();
        let mailer = FakeMail::default();

        // 1249 belongs to Globex, which has no email address.
        let err = send_with(
            &conn,
            db_path.parent().unwrap(),
            1249,
            AS_OF,
            "billing@example.test",
            None,
            &gateway,
            &FakePub::default(),
            &mailer,
        )
        .expect_err("nowhere to send it");

        let (status, json) = error_json(err).await;
        assert_eq!(status, StatusCode::CONFLICT, "{json}");
        assert_eq!(json["error"]["details"]["reason"], "client_missing_email");
        assert_eq!(json["error"]["details"]["step"], "precheck");
        assert_eq!(json["error"]["details"]["clientName"], "Globex");
        assert!(json["error"]["details"]["clientId"].is_i64(), "{json}");
        assert_eq!(*gateway.create_calls.borrow(), 0, "no link was created");
    }

    #[tokio::test]
    async fn sending_an_unknown_invoice_is_a_404_with_a_reason() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);

        let err = send_with(
            &conn,
            db_path.parent().unwrap(),
            9999,
            AS_OF,
            "billing@example.test",
            None,
            &FakeGw::default(),
            &FakePub::default(),
            &FakeMail::default(),
        )
        .expect_err("no such invoice");

        let (status, json) = error_json(err).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{json}");
        assert_eq!(json["error"]["details"]["reason"], "invoice_not_found");
        assert_eq!(json["error"]["details"]["step"], "load");
    }

    #[cfg(feature = "pdf")]
    #[tokio::test]
    async fn a_publish_failure_is_a_502_naming_the_step_and_the_service() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let mailer = FakeMail::default();

        let err = send_with(
            &conn,
            db_path.parent().unwrap(),
            1252,
            AS_OF,
            "billing@example.test",
            None,
            &FakeGw::default(),
            &ForbiddenPub,
            &mailer,
        )
        .expect_err("R2 refused");

        let (status, json) = error_json(err).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{json}");
        assert_eq!(json["error"]["code"], "upstream_failed");
        assert_eq!(json["error"]["details"]["reason"], "send_failed");
        assert_eq!(json["error"]["details"]["step"], "publish");
        assert_eq!(json["error"]["details"]["service"], "r2");
        assert_eq!(json["error"]["details"]["emailSent"], false);
        assert_eq!(json["error"]["details"]["invoiceStatus"], "draft");
        assert_eq!(
            json["error"]["details"]["completed"],
            serde_json::json!(["load", "precheck", "payment_link", "render"])
        );
        // R2's own words, so the operator has something to search for.
        assert!(
            json["error"]["message"]
                .as_str()
                .unwrap()
                .contains("SignatureDoesNotMatch"),
            "{json}"
        );
        assert_eq!(*mailer.sent.borrow(), 0, "no email went out");

        // And the invoice is still a draft, so a retry is the whole fix.
        assert_eq!(
            crate::invoicing::invoices::get_invoice_by_number(&conn, 1252)
                .unwrap()
                .status,
            "draft"
        );
    }

    #[cfg(not(feature = "pdf"))]
    #[tokio::test]
    async fn a_send_without_the_pdf_feature_is_a_501_at_the_render_step() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);

        let err = send_with(
            &conn,
            db_path.parent().unwrap(),
            1252,
            AS_OF,
            "billing@example.test",
            None,
            &FakeGw::default(),
            &FakePub::default(),
            &FakeMail::default(),
        )
        .expect_err("nothing to attach");

        let (status, json) = error_json(err).await;
        assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{json}");
        assert_eq!(json["error"]["code"], "feature_disabled");
        assert_eq!(json["error"]["details"]["step"], "render");
        assert_eq!(json["error"]["details"]["emailSent"], false);
    }

    #[cfg(feature = "pdf")]
    #[test]
    fn a_send_with_an_unreadable_settings_file_succeeds_after_the_email_went() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let mailer = FakeMail::default();
        break_settings();

        let result = send_with(
            &conn,
            db_path.parent().unwrap(),
            1252,
            AS_OF,
            "billing@example.test",
            None,
            &FakeGw::default(),
            &FakePub::default(),
            &mailer,
        )
        .expect("the send succeeded, so the answer does too");

        assert_eq!(*mailer.sent.borrow(), 1);
        let json = serde_json::to_value(&result).expect("serializes");
        assert_eq!(json["invoice"]["status"], "sent");
        assert!(json["invoice"]["remindersWarning"].is_string(), "{json}");
    }

    #[cfg(feature = "pdf")]
    #[test]
    fn a_successful_send_answers_with_the_step_trace_and_the_refreshed_invoice() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let gateway = FakeGw::default();
        let mailer = FakeMail::default();

        let result = send_with(
            &conn,
            db_path.parent().unwrap(),
            1252,
            AS_OF,
            "billing@example.test",
            None,
            &gateway,
            &FakePub::default(),
            &mailer,
        )
        .expect("sends");

        let json = serde_json::to_value(&result).expect("serializes");
        assert_eq!(
            json["steps"],
            serde_json::json!([
                { "step": "load", "outcome": "ok" },
                { "step": "precheck", "outcome": "ok" },
                { "step": "payment_link", "outcome": "ok" },
                { "step": "render", "outcome": "ok" },
                { "step": "publish", "outcome": "ok" },
                { "step": "email", "outcome": "ok" },
                { "step": "record", "outcome": "ok" },
            ])
        );
        assert!(json["publicUrl"]
            .as_str()
            .unwrap()
            .starts_with("https://billing.example.test/i/"));
        assert_eq!(json["paymentLinkUrl"], "https://buy.stripe.com/fake");

        // The refreshed detail: the status has just moved, and a body echoing
        // only what was sent would be showing the draft.
        assert_eq!(json["invoice"]["status"], "sent");
        assert_eq!(json["invoice"]["canEdit"], false);
        assert!(
            json["invoice"].get("token").is_none(),
            "token leaked: {json}"
        );
        assert_eq!(*mailer.sent.borrow(), 1);

        // A resend reuses the link the client was already given.
        let again = send_with(
            &conn,
            db_path.parent().unwrap(),
            1252,
            AS_OF,
            "billing@example.test",
            None,
            &gateway,
            &FakePub::default(),
            &mailer,
        )
        .expect("resends");
        let again = serde_json::to_value(&again).expect("serializes");
        assert_eq!(again["steps"][2]["outcome"], "reused");
        assert_eq!(*gateway.create_calls.borrow(), 1);
    }

    #[test]
    fn sync_reports_recorded_checked_and_per_invoice_failures() {
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);

        // Only 1251 carries a payment link and is still open.
        let report = sync_with(&conn, AS_OF, &PayingGw).expect("syncs");
        let json = serde_json::to_value(&report).expect("serializes");
        assert_eq!(json["recorded"], 1);
        assert_eq!(json["invoicesChecked"], 1);
        assert_eq!(json["failures"], serde_json::json!([]));
    }

    /// A run where every invoice failed is the only failure a sync answers with
    /// — and it is the gateway's, not ours.
    #[tokio::test]
    async fn a_sync_that_failed_everywhere_is_a_502() {
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);

        let err = sync_with(&conn, AS_OF, &BrokenLinkGw).expect_err("stripe refused");
        let (status, json) = error_json(err).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{json}");
        assert_eq!(json["error"]["code"], "upstream_failed");
        assert_eq!(json["error"]["details"]["service"], "stripe");
        assert!(
            json["error"]["message"]
                .as_str()
                .unwrap()
                .contains("no such payment link"),
            "{json}"
        );
    }

    /// One bad payment link does not hide the payments the run did record.
    #[test]
    fn sync_carries_a_partial_failure_back_as_data() {
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        // A second open invoice with a link Stripe will refuse.
        crate::invoicing::invoices::set_payment_link(
            &conn,
            crate::invoicing::invoices::get_invoice_by_number(&conn, 1250)
                .unwrap()
                .id,
            "plink_seed_1250",
            "https://buy.stripe.com/test_seed_1250",
        )
        .unwrap();

        struct OnlyOneWorks;
        impl PaymentGateway for OnlyOneWorks {
            fn deactivate_payment_link(&self, _id: &str) -> NigelResult<()> {
                unreachable!("deactivation belongs to void, not to this path")
            }
            fn create_payment_link(&self, _i: &Invoice, _c: &Client) -> NigelResult<PaymentLink> {
                unreachable!()
            }
            fn paid_sessions(&self, id: &str) -> NigelResult<Vec<PaidSession>> {
                if id == "plink_seed_1250" {
                    return Err(NigelError::Other(format!(
                        "stripe 404: no such payment link {id}"
                    )));
                }
                Ok(vec![PaidSession {
                    session_id: format!("cs_{id}"),
                    amount: 100.0,
                    paid_at: None,
                }])
            }
        }

        let report = sync_with(&conn, AS_OF, &OnlyOneWorks).expect("a partial run still answers");
        let json = serde_json::to_value(&report).expect("serializes");
        assert_eq!(json["recorded"], 1);
        assert_eq!(json["invoicesChecked"], 2);
        assert_eq!(json["failures"][0]["number"], 1250);
        assert!(
            json["failures"][0]["message"]
                .as_str()
                .unwrap()
                .contains("no such payment link"),
            "{json}"
        );
    }

    #[tokio::test]
    async fn a_locked_database_refuses_both_preview_routes() {
        let (_dir, db_path) = seeded_db();
        encrypt(&db_path);
        let (app, token) = app_for(&db_path);

        for uri in PREVIEW_ROUTES {
            let (status, body) = get_json(&app, uri, &token).await;
            assert_eq!(status, StatusCode::LOCKED, "{uri} while locked: {body}");
            assert_eq!(body["error"]["code"], "locked", "for {uri}");
        }
    }

    #[tokio::test]
    async fn duplicating_answers_the_new_draft_at_201() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let source = ok_json(&app, "/api/invoices/1251", &token).await;

        let (status, body) =
            post_json(&app, "/api/invoices/1251/duplicate", &token, &json!({})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["number"], 1253, "{body}");
        assert_eq!(body["status"], "draft", "{body}");
        assert_eq!(body["clientId"], source["clientId"], "{body}");
        assert_eq!(body["currency"], source["currency"], "{body}");
        assert_eq!(body["total"], source["total"], "{body}");
        assert_eq!(body["publishedAt"], serde_json::Value::Null, "{body}");
        assert_eq!(body["voidedAt"], serde_json::Value::Null, "{body}");
        assert_eq!(body["publicUrl"], serde_json::Value::Null, "{body}");
        assert_eq!(body["canEdit"], true, "{body}");

        let source_items = source["items"].as_array().unwrap();
        let copied = body["items"].as_array().unwrap();
        assert_eq!(copied.len(), source_items.len(), "{body}");
        for (from, to) in source_items.iter().zip(copied) {
            assert_eq!(to["description"], from["description"]);
            assert_eq!(to["quantity"], from["quantity"]);
            assert_eq!(to["unitAmount"], from["unitAmount"]);
        }
    }

    #[tokio::test]
    async fn duplicating_an_invoice_that_is_not_there_is_a_404() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, body) =
            post_json(&app, "/api/invoices/9999/duplicate", &token, &json!({})).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(
            body["error"]["details"]["reason"], "invoice_not_found",
            "{body}"
        );
    }

    // -----------------------------------------------------------------------
    // Email greeting and preview
    // -----------------------------------------------------------------------

    fn set_invoice_greeting(db_path: &std::path::Path, text: &str) {
        crate::db::set_metadata(
            &open_db(db_path),
            crate::invoicing::greeting::INVOICE_GREETING_KEY,
            text,
        )
        .expect("greeting");
    }

    #[tokio::test]
    async fn the_email_preview_uses_the_default_an_override_or_none() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        set_invoice_greeting(&db_path, "Thanks for working with Initech.");
        let (app, token) = app_for(&db_path);
        let uri = "/api/invoices/1252/email-preview";

        let (status, body) = post_json(&app, uri, &token, &serde_json::json!({})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let email = &body["emails"][0];
        assert_eq!(email["role"], "client");
        assert_eq!(email["to"], "billing@nw.test");
        assert_eq!(email["cc"], serde_json::json!([]));
        assert_eq!(email["subject"], "Invoice #1252");
        assert_eq!(email["attachments"], serde_json::json!(["invoice.pdf"]));
        let text = email["body"].as_str().unwrap();
        assert!(
            text.starts_with("Thanks for working with Initech.\n\nInvoice #1252\n\n"),
            "{text}"
        );
        assert!(text.contains("Pay now: [link created when sent]"), "{text}");
        assert_eq!(
            body["linkPlaceholders"],
            serde_json::json!(["[link created when sent]"])
        );

        let (_, body) = post_json(
            &app,
            uri,
            &token,
            &serde_json::json!({ "greeting": "  Hi Juniper Labs,\nSee attached.  " }),
        )
        .await;
        assert!(
            body["emails"][0]["body"]
                .as_str()
                .unwrap()
                .starts_with("Hi Juniper Labs,\nSee attached.\n\nInvoice #1252\n\n"),
            "{body}"
        );

        let (_, body) = post_json(&app, uri, &token, &serde_json::json!({ "greeting": "" })).await;
        assert!(
            body["emails"][0]["body"]
                .as_str()
                .unwrap()
                .starts_with("Invoice #1252\n\n"),
            "{body}"
        );

        // Nothing was published, linked or recorded.
        let detail = ok_json(&app, "/api/invoices/1252", &token).await;
        assert_eq!(detail["status"], "draft", "{detail}");
        assert_eq!(detail["stripePaymentLinkUrl"], serde_json::Value::Null);
        assert_eq!(detail["publishedAt"], serde_json::Value::Null);
        assert_eq!(detail["emailGreeting"], serde_json::Value::Null);
    }

    #[tokio::test]
    async fn the_email_preview_fills_placeholders_and_refuses_unknown_ones() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);
        let uri = "/api/invoices/1252/email-preview";

        let (status, body) = post_json(
            &app,
            uri,
            &token,
            &serde_json::json!({ "greeting": "Hi ${firstName}, invoice ${invoiceNumber} for ${clientName} is ${amountDue}." }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let text = body["emails"][0]["body"].as_str().unwrap();
        let opening = text.split("\n\n").next().unwrap();
        assert!(
            opening.starts_with("Hi Northwind Traders, invoice 1252 for Northwind Traders is "),
            "the contact has no name, so firstName is the client's name: {text}"
        );
        assert!(!opening.contains("${"), "{text}");

        let (status, body) = post_json(
            &app,
            uri,
            &token,
            &serde_json::json!({ "greeting": "Hi ${frstName}" }),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["error"]["code"], "greeting_invalid", "{body}");
        assert!(
            body["error"]["message"]
                .as_str()
                .unwrap()
                .contains("${frstName}"),
            "{body}"
        );

        let (status, body) = post_json(
            &app,
            uri,
            &token,
            &serde_json::json!({ "greeting": "About ${documentTitle}" }),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "a document placeholder is not offered on an invoice: {body}"
        );
    }

    #[tokio::test]
    async fn the_email_preview_refuses_what_the_send_would_refuse() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, body) = post_json(
            &app,
            "/api/invoices/1247/email-preview",
            &token,
            &serde_json::json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "void");

        // 1249 belongs to Globex, which has no email address.
        let (status, body) = post_json(
            &app,
            "/api/invoices/1249/email-preview",
            &token,
            &serde_json::json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "client_missing_email");
        assert_eq!(body["error"]["details"]["clientName"], "Globex");

        let (status, body) = post_json(
            &app,
            "/api/invoices/9999/email-preview",
            &token,
            &serde_json::json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "invoice_not_found");

        let long = "a".repeat(crate::invoicing::greeting::EMAIL_GREETING_MAX_CHARS + 1);
        let (status, body) = post_json(
            &app,
            "/api/invoices/1252/email-preview",
            &token,
            &serde_json::json!({ "greeting": long }),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["error"]["code"], "greeting_invalid");
    }

    #[tokio::test]
    async fn a_greeting_over_the_limit_refuses_the_send_before_any_network_call() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let gateway = FakeGw::default();
        let publisher = FakePub::default();
        let mailer = FakeMail::default();
        let long = "a".repeat(crate::invoicing::greeting::EMAIL_GREETING_MAX_CHARS + 1);

        let err = send_with(
            &conn,
            db_path.parent().unwrap(),
            1252,
            AS_OF,
            "billing@example.test",
            Some(&long),
            &gateway,
            &publisher,
            &mailer,
        )
        .expect_err("too long");

        let (status, json) = error_json(err).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{json}");
        assert_eq!(json["error"]["code"], "greeting_invalid");
        assert_eq!(json["error"]["details"]["step"], "precheck");
        assert_eq!(*gateway.create_calls.borrow(), 0);
        assert!(publisher.pairs.borrow().is_empty());
        assert_eq!(*mailer.sent.borrow(), 0);
    }

    #[tokio::test]
    async fn an_unknown_placeholder_refuses_the_send_before_any_network_call() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = open_db(&db_path);
        let gateway = FakeGw::default();
        let publisher = FakePub::default();
        let mailer = FakeMail::default();

        let err = send_with(
            &conn,
            db_path.parent().unwrap(),
            1252,
            AS_OF,
            "billing@example.test",
            Some("Hi ${frstName}"),
            &gateway,
            &publisher,
            &mailer,
        )
        .expect_err("unknown placeholder");

        let (status, json) = error_json(err).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{json}");
        assert_eq!(json["error"]["code"], "greeting_invalid");
        let details = &json["error"]["details"];
        assert_eq!(details["placeholder"], "frstName", "{json}");
        assert_eq!(details["step"], "precheck", "{json}");
        assert!(details.get("maxChars").is_none(), "{json}");
        assert!(details.get("field").is_none(), "{json}");
        assert_eq!(*gateway.create_calls.borrow(), 0);
        assert!(publisher.pairs.borrow().is_empty());
        assert_eq!(*mailer.sent.borrow(), 0);
    }

    #[tokio::test]
    async fn a_send_or_preview_body_with_an_unknown_field_is_a_400() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        for (uri, body) in [
            (
                "/api/invoices/1252/send",
                serde_json::json!({ "confirm": true, "greting": "Hi" }),
            ),
            (
                "/api/invoices/1252/email-preview",
                serde_json::json!({ "greting": "Hi" }),
            ),
        ] {
            let (status, json) = post_json(&app, uri, &token, &body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {json}");
        }
    }

    #[cfg(feature = "pdf")]
    #[test]
    fn a_send_carries_the_default_an_override_or_no_greeting_and_records_it() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        set_invoice_greeting(&db_path, "  Thanks for working with Initech.  ");
        let conn = open_db(&db_path);
        let gateway = FakeGw::default();
        let mailer = FakeMail::default();
        let send = |greeting: Option<&str>| {
            let result = send_with(
                &conn,
                db_path.parent().unwrap(),
                1252,
                AS_OF,
                "billing@example.test",
                greeting,
                &gateway,
                &FakePub::default(),
                &mailer,
            )
            .expect("sends");
            let json = serde_json::to_value(&result).expect("serializes");
            let body = mailer.bodies.borrow().last().cloned().expect("a body");
            (json["invoice"]["emailGreeting"].clone(), body)
        };

        let (stored, body) = send(None);
        assert_eq!(stored, "Thanks for working with Initech.");
        assert!(
            body.starts_with("Thanks for working with Initech.\n\nInvoice #1252\n\n"),
            "{body}"
        );

        let (stored, body) = send(Some("  Hello again, Acme.  "));
        assert_eq!(stored, "Hello again, Acme.");
        assert!(
            body.starts_with("Hello again, Acme.\n\nInvoice #1252\n\n"),
            "{body}"
        );

        let (stored, body) = send(Some(""));
        assert_eq!(stored, serde_json::Value::Null);
        assert!(body.starts_with("Invoice #1252\n\n"), "{body}");
        assert_eq!(*mailer.sent.borrow(), 3);
    }
}
