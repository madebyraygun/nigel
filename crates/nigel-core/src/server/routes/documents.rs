//! Documents: the list, one document in full, the active kinds, the sandboxed
//! preview of the page a signer would receive, filing, editing, replacing a
//! draft's PDF and revising, the send, the manual responses, countersigning,
//! withdrawal, the response sync and an executed document's signing record.
//!
//! A PDF being filed, replacing a draft's or revising a document arrives as
//! multipart and goes through the uploads spool like a statement does: its name
//! is sanitized, its bytes must open with the PDF header, and it is parked
//! owner-only on disk, read back, handed to the data layer and removed whatever
//! the outcome.
//!
//! Every `can*` flag the detail response reports is `guards::can` — the table
//! the data layer enforces — plus the archived-client check for the actions
//! whose data-layer functions make it, so a flag never disagrees with the 409
//! it predicts.
//!
//! No token crosses the wire as a field. A sent version's recipients carry the
//! computed `pageUrl`, and a send answers each recipient's link as it was
//! emailed; those are the only places a recipient's address appears.

use std::path::Path;
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::multipart::MultipartRejection;
use axum::extract::{DefaultBodyLimit, Multipart, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::documents::guards::{can, ensure_client_active_for_documents, Action};
use crate::documents::kinds::{list_kinds, reactivate_kind};
use crate::documents::lifecycle::{
    republish_after_change, revise_with_republish, withdraw_with_teardown,
};
use crate::documents::model::{
    validate_moment, ChangeRequest, Document, DocumentKind, DocumentListRow, DocumentReminder,
    DocumentStatus, DocumentVersion, NewRecipient, Recipient, RecipientRole, Signature,
};
use crate::documents::record::{
    record_countersign, record_decline, record_manual_accept, record_manual_change_request,
};
use crate::documents::render::{
    attachment_name, render_recipient_page, CcClosing, PageContext, PageRecipient, PageState,
};
use crate::documents::replace::replace_draft_pdf;
use crate::documents::send::{
    default_signer, preview_document_email, preview_recipients, send_document_traced,
    with_carried_ccs, DocumentSendStep, RecipientLink, SendContext,
};
use crate::documents::signing_record::{
    generate_signing_record, merge_kept_record, read_executed_copy, read_signing_record,
    KeptRecord, PDF_UNAVAILABLE,
};
use crate::documents::store::{
    carried_over_ccs, document_record, file_document, get_document, latest_version, list_documents,
    read_version_pdf, update_document, version_file_missing, DocumentFilter, DocumentUpdate,
    NewDocument,
};
use crate::documents::sync::{sync_documents, DocumentSyncReport};
use crate::error::NigelError;
use crate::invoicing::clients::get_client;
use crate::invoicing::gateway::{DocumentPublisher, Mailer, ResponseSource};
use crate::invoicing::greeting::{self, EmailPreview};
use crate::invoicing::send::StepOutcome;
use crate::invoicing::wiring::{
    build_document_clients, company_name, complete_execution_configured, document_mailer_setup,
    notify_ccs_configured, optional_document_publisher, optional_response_source,
    regenerate_signing_record_configured,
};
use crate::settings::DocumentsConfig;

use super::super::error::{ApiError, ApiErrorCode, ApiResult};
use super::super::extract::{ApiJson, ApiPath};
use super::super::state::AppState;
use super::super::uploads::{self, UploadArea};
use super::imports::multipart_error;
use super::invoices::{misconfigured, not_configured};
use super::{not_found_because, with_conn, with_conn_api, CancelRequest};
use crate::documents::withdraw_notice::{
    check_before_withdrawal, notify_withdrawal, response_caution, withdrawal_addressees,
    withdrawal_audience, ResponseCheck, WithdrawalWords,
};
use crate::invoicing::cancellation::{
    clean_cancel_note, ensure_shown, note_caution, Addressee, CancellationEmails, Opening,
};
use crate::invoicing::email_templates::EmailKind;
use crate::invoicing::gateway::Unavailable;
use crate::invoicing::greeting::GreetingKind;

pub fn routes() -> Router<AppState> {
    let upload_limit = || DefaultBodyLimit::max(uploads::MAX_UPLOAD_BYTES);
    Router::new()
        .route(
            "/documents",
            get(list).merge(post(file).layer(upload_limit())),
        )
        .route("/documents/{id}", get(detail).patch(edit))
        .route("/documents/sync", post(sync))
        .route("/documents/{id}/send", post(send))
        .route("/documents/{id}/email-preview", post(email_preview))
        .route("/documents/{id}/accept", post(accept))
        .route("/documents/{id}/request-changes", post(request_changes))
        .route("/documents/{id}/decline", post(decline))
        .route("/documents/{id}/countersign", post(countersign))
        .route("/documents/{id}/withdraw", post(withdraw))
        .route(
            "/documents/{id}/withdraw-recipients",
            get(withdraw_recipients),
        )
        .route("/documents/{id}/revise", post(revise).layer(upload_limit()))
        .route(
            "/documents/{id}/replace",
            post(replace).layer(upload_limit()),
        )
        .route("/documents/{id}/preview", get(preview_html))
        .route("/documents/{id}/preview.pdf", get(preview_pdf))
        .route(
            "/documents/{id}/signing-record.pdf",
            get(signing_record_pdf),
        )
        .route(
            "/documents/{id}/signing-record",
            post(republish_signing_record),
        )
        .route("/documents/{id}/executed.pdf", get(executed_copy_pdf))
        .route("/document-kinds", get(kinds))
        .route("/document-kinds/{id}/reactivate", post(reactivate))
}

// ---------------------------------------------------------------------------
// Responses
// ---------------------------------------------------------------------------

/// One document with every version and what may be done to it next.
///
/// The document's own fields are flattened, so its `token` stays skipped.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DocumentDetail {
    #[serde(flatten)]
    document: Document,
    client_name: String,
    versions: Vec<VersionDetail>,
    can_edit: bool,
    can_replace: bool,
    can_send: bool,
    can_revise: bool,
    can_accept: bool,
    can_request_changes: bool,
    can_decline: bool,
    can_countersign: bool,
    can_withdraw: bool,
    can_republish_signing_record: bool,
}

/// A document after an action whose follow-up work is best-effort: the action
/// stood, and `warnings` says what could not be published.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ActionResult {
    /// Absent when the reload after the committed write failed; `warnings`
    /// then says so.
    #[serde(flatten)]
    document: Option<DocumentDetail>,
    warnings: Vec<String>,
    /// For a withdrawal: who was emailed, and who was not.
    #[serde(skip_serializing_if = "Option::is_none")]
    emails: Option<CancellationEmails>,
}

impl ActionResult {
    fn after_commit(
        conn: &Connection,
        data_dir: &Path,
        id: i64,
        mut warnings: Vec<String>,
    ) -> Self {
        let document = detail_after_commit(conn, data_dir, id, &mut warnings);
        ActionResult {
            document,
            warnings,
            emails: None,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct VersionDetail {
    #[serde(flatten)]
    version: DocumentVersion,
    recipients: Vec<RecipientDetail>,
    /// The people the version copies, each with their read-only page.
    ccs: Vec<RecipientDetail>,
    signatures: Vec<Signature>,
    change_requests: Vec<ChangeRequest>,
    /// The reminders emailed about the version, oldest first.
    reminders: Vec<DocumentReminder>,
    /// `true` when the version's PDF is absent from the data directory.
    file_missing: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RecipientDetail {
    #[serde(flatten)]
    recipient: Recipient,
    /// The recipient's published page, or `null` when the version was never
    /// sent or there is no valid documents base URL.
    page_url: Option<String>,
}

// ---------------------------------------------------------------------------
// Loading
// ---------------------------------------------------------------------------

/// The documents base a page address is built on, when one is configured and
/// would produce a working link — the check `build_document_clients` makes, so
/// the read path and the send path agree about which addresses are real.
fn documents_base() -> Option<String> {
    let cfg = crate::settings::documents_config();
    let base = crate::settings::derive_documents_base(
        cfg.documents_base_url.as_deref(),
        cfg.invoicing.public_base_url.as_deref(),
    )?;
    crate::invoicing::r2::validate_documents_base(&base, cfg.documents_base_url.is_some()).ok()?;
    Some(base)
}

/// The detail after a write has committed. The write stands whatever the
/// reload does, so a failed reload is a warning and never an error: an error
/// would invite a retry of something already done.
fn detail_after_commit(
    conn: &Connection,
    data_dir: &Path,
    id: i64,
    warnings: &mut Vec<String>,
) -> Option<DocumentDetail> {
    match detail_for(conn, data_dir, id) {
        Ok(detail) => Some(detail),
        Err(e) => {
            warnings.push(format!(
                "Warning: that went through, but Nigel could not reload the document ({}); refresh to see it.",
                e.message()
            ));
            None
        }
    }
}

fn detail_for(conn: &Connection, data_dir: &Path, id: i64) -> ApiResult<DocumentDetail> {
    let record =
        document_record(conn, id).map_err(|e| not_found_because(e, "document_not_found"))?;
    let status = record.document.status;
    let client_active = ensure_client_active_for_documents(conn, record.document.client_id).is_ok();
    let base = documents_base();
    let token = record.document.token.clone();

    let versions = record
        .versions
        .into_iter()
        .map(|v| {
            let sent = v.version.sent_at.is_some();
            let detail = |list: Vec<Recipient>| -> Vec<RecipientDetail> {
                list.into_iter()
                    .map(|recipient| RecipientDetail {
                        page_url: base.as_deref().filter(|_| sent).map(|base| {
                            crate::invoicing::r2::document_page_url(base, &token, &recipient.token)
                        }),
                        recipient,
                    })
                    .collect()
            };
            let recipients = detail(v.recipients);
            let ccs = detail(v.ccs);
            VersionDetail {
                file_missing: version_file_missing(data_dir, &v.version),
                version: v.version,
                recipients,
                ccs,
                signatures: v.signatures,
                change_requests: v.change_requests,
                reminders: v.reminders,
            }
        })
        .collect();

    Ok(DocumentDetail {
        document: record.document,
        client_name: record.client_name,
        versions,
        can_edit: can(status, Action::Edit),
        can_replace: can(status, Action::Replace) && client_active,
        can_send: can(status, Action::Send) && client_active,
        can_revise: can(status, Action::Revise) && client_active,
        can_accept: can(status, Action::Accept),
        can_request_changes: can(status, Action::RequestChanges),
        can_decline: can(status, Action::Decline),
        can_countersign: can(status, Action::Countersign),
        can_withdraw: can(status, Action::Withdraw),
        can_republish_signing_record: status == DocumentStatus::Executed,
    })
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// The list filters, taken as strings so a malformed one lands in the error
/// envelope instead of axum's plain-text `Query` rejection.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListQuery {
    client_id: Option<String>,
    status: Option<String>,
    kind: Option<String>,
}

fn parse_status(value: &str) -> ApiResult<DocumentStatus> {
    DocumentStatus::parse(value).ok_or_else(|| {
        let valid: Vec<&str> = DocumentStatus::ALL.iter().map(|s| s.as_str()).collect();
        ApiError::bad_request(format!(
            "Unknown status: {value}. Use one of: {}.",
            valid.join(", ")
        ))
    })
}

async fn list(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
) -> ApiResult<Json<Vec<DocumentListRow>>> {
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
    let filter = DocumentFilter {
        client_id,
        status: query.status.as_deref().map(parse_status).transpose()?,
        kind: query.kind,
    };

    let rows = with_conn_api(&state, move |conn| {
        if let Some(id) = client_id {
            crate::invoicing::clients::ensure_client_exists(conn, id)
                .map_err(|e| not_found_because(e, "client_not_found"))?;
        }
        Ok(list_documents(conn, &filter)?)
    })
    .await?;
    Ok(Json(rows))
}

async fn detail(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<i64>,
) -> ApiResult<Json<DocumentDetail>> {
    let data_dir = state.data_dir();
    let detail = with_conn_api(&state, move |conn| detail_for(conn, &data_dir, id)).await?;
    Ok(Json(detail))
}

/// Taken as a string so an unrecognised value lands in the error envelope
/// instead of axum's plain-text `Query` rejection.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KindsQuery {
    include_inactive: Option<String>,
}

async fn kinds(
    State(state): State<AppState>,
    Query(query): Query<KindsQuery>,
) -> ApiResult<Json<Vec<DocumentKind>>> {
    let include_inactive = match query.include_inactive.as_deref() {
        None | Some("false") => false,
        Some("true") => true,
        Some(value) => {
            return Err(ApiError::bad_request(format!(
                "Invalid `includeInactive`: expected true or false, got \"{value}\"."
            )))
        }
    };
    let kinds = with_conn(&state, move |conn| list_kinds(conn, include_inactive)).await?;
    Ok(Json(kinds))
}

/// `POST /api/document-kinds/{id}/reactivate` — offer a deactivated kind for
/// new documents again. An active kind is `409 already_active`.
async fn reactivate(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<i64>,
) -> ApiResult<Json<DocumentKind>> {
    let kind = with_conn_api(&state, move |conn| {
        reactivate_kind(conn, id).map_err(|e| not_found_because(e, "kind_not_found"))?;
        list_kinds(conn, true)?
            .into_iter()
            .find(|k| k.id == id)
            .ok_or_else(|| {
                ApiError::not_found_because(
                    format!("Document kind not found: id {id}"),
                    "kind_not_found",
                )
            })
    })
    .await?;
    Ok(Json(kind))
}

// ---------------------------------------------------------------------------
// Filing, editing and revising
// ---------------------------------------------------------------------------

/// The text fields and the one file of a multipart form.
struct Form {
    fields: Vec<(String, String)>,
    file: Option<(String, Bytes)>,
}

impl Form {
    fn field(&self, name: &str) -> ApiResult<&str> {
        self.fields
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, value)| value.as_str())
            .ok_or_else(|| {
                ApiError::bad_request(format!("Expected a multipart form field named `{name}`."))
            })
    }

    /// The file, with its name sanitized and its bytes checked as a PDF.
    fn pdf(self) -> ApiResult<(String, Bytes)> {
        let Some((raw_name, bytes)) = self.file else {
            return Err(ApiError::bad_request(
                "Expected a multipart form with a file field named `file`.",
            ));
        };
        let filename = uploads::sanitize_filename_for(&raw_name, UploadArea::Document)
            .map_err(ApiError::bad_request)?;
        uploads::check_content(UploadArea::Document, &bytes).map_err(ApiError::bad_request)?;
        Ok((filename, bytes))
    }
}

async fn read_form(multipart: Result<Multipart, MultipartRejection>) -> ApiResult<Form> {
    let mut multipart = multipart.map_err(|r| ApiError::bad_request(r.body_text()))?;
    let mut form = Form {
        fields: Vec::new(),
        file: None,
    };
    while let Some(field) = multipart.next_field().await.map_err(multipart_error)? {
        let name = field.name().unwrap_or_default().to_owned();
        match field.file_name().map(str::to_owned) {
            Some(filename) if form.file.is_none() => {
                let bytes = field.bytes().await.map_err(multipart_error)?;
                form.file = Some((filename, bytes));
            }
            Some(_) => {}
            None => {
                let value = field.text().await.map_err(multipart_error)?;
                form.fields.push((name, value));
            }
        }
    }
    Ok(form)
}

/// Park the upload in the spool, hand what is read back from disk to `work`,
/// and remove it whether or not `work` succeeded.
fn through_spool<T>(
    db_path: &Path,
    filename: &str,
    bytes: &[u8],
    work: impl FnOnce(&[u8]) -> ApiResult<T>,
) -> ApiResult<T> {
    let dir = uploads::uploads_dir(db_path);
    uploads::purge_stale(&dir, uploads::MAX_AGE);
    let stored = uploads::store(&dir, filename, bytes)?;
    let result = std::fs::read(&stored.path)
        .map_err(|e| ApiError::from(NigelError::from(e)))
        .and_then(|pdf| work(&pdf));
    uploads::delete(&dir, &stored.id);
    result
}

/// `POST /api/documents` — file a PDF for a client as a new draft.
async fn file(
    State(state): State<AppState>,
    multipart: Result<Multipart, MultipartRejection>,
) -> ApiResult<(StatusCode, Json<DocumentDetail>)> {
    let form = read_form(multipart).await?;
    let raw_client = form.field("clientId")?;
    let client_id = raw_client.trim().parse::<i64>().map_err(|_| {
        ApiError::bad_request(format!(
            "Invalid `clientId`: expected a client id, got \"{raw_client}\"."
        ))
    })?;
    let kind = form.field("kind")?.to_owned();
    let title = form.field("title")?.to_owned();
    let (filename, bytes) = form.pdf()?;
    let today = crate::clock::today();

    let detail = with_conn_api(&state, {
        let state = state.clone();
        move |conn| {
            through_spool(&state.db_path(), &filename, &bytes, |pdf| {
                let new = NewDocument {
                    client_id,
                    kind: &kind,
                    title: &title,
                };
                let id = file_document(conn, &state.data_dir(), &new, pdf, &today)
                    .map_err(|e| not_found_because(e, "client_not_found"))?;
                detail_for(conn, &state.data_dir(), id)
            })
        }
    })
    .await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EditRequest {
    title: Option<String>,
    kind: Option<String>,
}

/// `PATCH /api/documents/{id}` — retitle or rekind a draft.
async fn edit(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<i64>,
    ApiJson(request): ApiJson<EditRequest>,
) -> ApiResult<Json<DocumentDetail>> {
    let today = crate::clock::today();
    let update = DocumentUpdate {
        title: request.title,
        kind: request.kind,
    };
    let data_dir = state.data_dir();
    let detail = with_conn_api(&state, move |conn| {
        update_document(conn, id, &update, &today)
            .map_err(|e| not_found_because(e, "document_not_found"))?;
        detail_for(conn, &data_dir, id)
    })
    .await?;
    Ok(Json(detail))
}

/// `POST /api/documents/{id}/replace` — swap the PDF of a draft's latest,
/// unsent version, keeping its client, kind, title and version number.
async fn replace(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<i64>,
    multipart: Result<Multipart, MultipartRejection>,
) -> ApiResult<Json<DocumentDetail>> {
    let (filename, bytes) = read_form(multipart).await?.pdf()?;
    let today = crate::clock::today();

    let detail = with_conn_api(&state, {
        let state = state.clone();
        move |conn| {
            through_spool(&state.db_path(), &filename, &bytes, |pdf| {
                replace_draft_pdf(conn, &state.data_dir(), id, pdf, &today)
                    .map_err(|e| not_found_because(e, "document_not_found"))?;
                detail_for(conn, &state.data_dir(), id)
            })
        }
    })
    .await?;
    Ok(Json(detail))
}

/// `POST /api/documents/{id}/revise` — add a new draft version.
///
/// When an earlier version was sent, its pages are closed and republished
/// through whatever this installation configured. That is best-effort: the new
/// version stands either way, and what could not be published comes back as
/// `warnings`.
async fn revise(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<i64>,
    multipart: Result<Multipart, MultipartRejection>,
) -> ApiResult<Json<ActionResult>> {
    let (filename, bytes) = read_form(multipart).await?.pdf()?;
    let today = crate::clock::today();
    let config = crate::settings::documents_config();
    let publisher = optional_document_publisher(&config);
    let source = optional_response_source(&config);

    let result = with_conn_api(&state, {
        let state = state.clone();
        move |conn| {
            through_spool(&state.db_path(), &filename, &bytes, |pdf| {
                let company = company_name(conn);
                let outcome = revise_with_republish(
                    conn,
                    &state.data_dir(),
                    id,
                    pdf,
                    &today,
                    &company,
                    publisher.as_ref(),
                    source.as_ref(),
                )
                .map_err(|e| not_found_because(e, "document_not_found"))?;
                Ok(ActionResult::after_commit(
                    conn,
                    &state.data_dir(),
                    id,
                    outcome.warnings,
                ))
            })
        }
    })
    .await?;
    Ok(Json(result))
}

// ---------------------------------------------------------------------------
// Send
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SendRecipient {
    name: String,
    email: String,
}

impl SendRecipient {
    fn into_recipient(self, role: RecipientRole) -> NewRecipient {
        NewRecipient::new(role, &self.name, &self.email)
    }
}

/// The whole body of a send request. With no `signer`, the client's billing
/// contact signs.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SendRequest {
    /// Absent or `false` refuses the request and sends nothing.
    #[serde(default)]
    confirm: bool,
    signer: Option<SendRecipient>,
    #[serde(default)]
    collaborators: Vec<SendRecipient>,
    /// Who to copy. Absent copies the people the last sent version copied,
    /// which carries them over a revise; `[]` copies nobody.
    cc: Option<Vec<SendRecipient>>,
    /// The emails' opening paragraph: absent is the saved default, `""` is
    /// none, anything else is that text, trimmed.
    greeting: Option<String>,
    /// The checksum of the PDF the sender looked at. When the draft now holds
    /// another PDF the send is refused as `pdf_changed`.
    checksum: Option<String>,
}

/// The body of an email preview request: the send's recipients and greeting,
/// with no `confirm`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EmailPreviewRequest {
    signer: Option<SendRecipient>,
    #[serde(default)]
    collaborators: Vec<SendRecipient>,
    cc: Option<Vec<SendRecipient>>,
    greeting: Option<String>,
}

/// The recipients a send names, with the client's billing contact as the
/// signer when none is named, and the last sent version's CCs when `cc` is
/// absent.
fn send_recipients(
    conn: &Connection,
    document: &Document,
    signer: Option<SendRecipient>,
    collaborators: Vec<SendRecipient>,
    cc: Option<Vec<SendRecipient>>,
) -> crate::error::Result<(Vec<NewRecipient>, Vec<String>)> {
    let signer = match signer {
        Some(signer) => signer.into_recipient(RecipientRole::Signer),
        None => default_signer(conn, document.client_id)?,
    };
    let named: Vec<NewRecipient> = std::iter::once(signer)
        .chain(
            collaborators
                .into_iter()
                .map(|c| c.into_recipient(RecipientRole::Collaborator)),
        )
        .collect();
    Ok(match cc {
        Some(cc) => (
            named
                .into_iter()
                .chain(cc.into_iter().map(|c| c.into_recipient(RecipientRole::Cc)))
                .collect(),
            Vec::new(),
        ),
        None => with_carried_ccs(named, carried_over_ccs(conn, document.id)?),
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SendStepResult {
    step: DocumentSendStep,
    outcome: StepOutcome,
}

/// A completed send: the refreshed detail, the trace, and each recipient's
/// page as it was emailed.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SendResult {
    /// `null` when the reload after the committed send failed; `warnings` then
    /// says so, and the send still stands.
    document: Option<DocumentDetail>,
    steps: Vec<SendStepResult>,
    links: Vec<RecipientLink>,
    config_warnings: Vec<String>,
    warnings: Vec<String>,
}

/// The documents base refused in the key-and-defect wording, never quoting the
/// configured value.
fn invalid_documents_base(config: &DocumentsConfig) -> Option<ApiError> {
    let base = crate::settings::derive_documents_base(
        config.documents_base_url.as_deref(),
        config.invoicing.public_base_url.as_deref(),
    )?;
    let message =
        crate::invoicing::r2::documents_base_defect(&base, config.documents_base_url.is_some())?;
    Some(ApiError::conflict(
        message,
        serde_json::json!({
            "reason": "invalid_public_base_url",
            "step": DocumentSendStep::Config.as_str(),
        }),
    ))
}

/// `POST /api/documents/{id}/send` — the whole publish, inside the request,
/// refused without `confirm: true` before any setting is read.
async fn send(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<i64>,
    ApiJson(request): ApiJson<SendRequest>,
) -> ApiResult<Json<SendResult>> {
    if !request.confirm {
        return Err(ApiError::bad_request(
            "Sending a document requires an explicit confirmation: post {\"confirm\": true}.",
        )
        .with_details(serde_json::json!({ "reason": "confirmation_required" })));
    }

    let config = crate::settings::documents_config();
    let status = crate::settings::documents_status(&config);
    if !status.send_configured {
        return Err(not_configured(
            "Sending documents",
            DocumentSendStep::Config.as_str(),
            &status.missing,
        ));
    }
    if let Some(err) = invalid_documents_base(&config) {
        return Err(err);
    }
    let company = with_conn(&state, |conn| Ok(company_name(conn))).await?;
    let clients = build_document_clients(config, &company)
        .map_err(|e| misconfigured(e, DocumentSendStep::Config.as_str()))?;
    let today = crate::clock::today();
    let warnings = clients.warnings().to_vec();

    let mut result = with_conn_api(&state, {
        let state = state.clone();
        move |conn| {
            send_with(
                conn,
                &state.data_dir(),
                id,
                request,
                &company,
                clients.response_url(),
                &today,
                clients.publisher(),
                clients.mail(),
                clients.source(),
            )
        }
    })
    .await?;
    result.config_warnings = warnings;
    Ok(Json(result))
}

/// The send with its publisher, mailer and response source passed in, so the orchestration runs
/// against fakes in tests and against the configured clients in `send`.
#[allow(clippy::too_many_arguments)]
fn send_with<P: DocumentPublisher, M: Mailer, R: ResponseSource>(
    conn: &Connection,
    data_dir: &Path,
    id: i64,
    request: SendRequest,
    ctx_company: &str,
    response_url: Option<&str>,
    today: &str,
    publisher: &P,
    mailer: &M,
    source: &R,
) -> ApiResult<SendResult> {
    let at_load =
        |e| not_found_because(e, "document_not_found").at_document_step(DocumentSendStep::Load);
    let document = get_document(conn, id).map_err(at_load)?;
    let (recipients, carried_notes) = send_recipients(
        conn,
        &document,
        request.signer,
        request.collaborators,
        request.cc,
    )
    .map_err(at_load)?;
    let greeting = greeting::document_default(conn)
        .and_then(|default| {
            greeting::resolve_greeting(
                request.greeting.as_deref(),
                &default,
                greeting::GreetingKind::Document,
            )
        })
        .map_err(|e| ApiError::from(e).at_document_step(DocumentSendStep::Load))?;

    let ctx = SendContext {
        data_dir,
        company: ctx_company,
        response_url,
        today,
        greeting: greeting.as_deref(),
        expected_checksum: request.checksum.as_deref(),
    };
    let mut outcome = send_document_traced(conn, id, &recipients, &ctx, publisher, mailer, source)?;
    outcome.warnings.splice(0..0, carried_notes);

    Ok(SendResult {
        document: detail_after_commit(conn, data_dir, id, &mut outcome.warnings),
        steps: outcome
            .steps
            .into_iter()
            .map(|(step, outcome)| SendStepResult { step, outcome })
            .collect(),
        links: outcome.links,
        config_warnings: Vec::new(),
        warnings: outcome.warnings,
    })
}

/// `POST /api/documents/{id}/email-preview` — the emails a send to these
/// recipients would deliver, one per recipient, from the subject and body
/// functions the send uses. It needs no documents configuration and makes no
/// network call: nothing is published, frozen or emailed. A document or a
/// recipient set the send would refuse is refused here with the send's error.
async fn email_preview(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<i64>,
    ApiJson(request): ApiJson<EmailPreviewRequest>,
) -> ApiResult<Json<EmailPreview>> {
    let preview = with_conn_api(&state, {
        let state = state.clone();
        move |conn| email_preview_for(conn, &state.data_dir(), id, request)
    })
    .await?;
    Ok(Json(preview))
}

fn email_preview_for(
    conn: &Connection,
    data_dir: &Path,
    id: i64,
    request: EmailPreviewRequest,
) -> ApiResult<EmailPreview> {
    let document =
        get_document(conn, id).map_err(|e| not_found_because(e, "document_not_found"))?;
    let (recipients, _) = send_recipients(
        conn,
        &document,
        request.signer,
        request.collaborators,
        request.cc,
    )?;
    let greeting = greeting::resolve_greeting(
        request.greeting.as_deref(),
        &greeting::document_default(conn)?,
        greeting::GreetingKind::Document,
    )?;
    Ok(preview_document_email(
        conn,
        data_dir,
        id,
        &recipients,
        &company_name(conn),
        greeting.as_deref(),
    )?)
}

// ---------------------------------------------------------------------------
// Manual responses and withdrawal
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AcceptRequest {
    name: String,
    title: Option<String>,
    date: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RequestChangesRequest {
    name: String,
    note: String,
    date: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeclineRequest {
    note: Option<String>,
    date: Option<String>,
}

/// The day a response is dated: the one given, validated, or today. Checked
/// before anything is recorded.
fn response_date(date: Option<String>) -> ApiResult<String> {
    let date = date.unwrap_or_else(crate::clock::today);
    Ok(validate_moment(&date, "date")?)
}

/// Record a response, then correct the published pages best-effort, and when
/// the response ends the signing (`closing`), tell the people copied on it:
/// the response stands whatever follows, and what could not be published or
/// emailed comes back as `warnings`.
async fn record_and_republish(
    state: &AppState,
    id: i64,
    closing: Option<CcClosing>,
    record: impl FnOnce(&Connection) -> crate::error::Result<()> + Send + 'static,
) -> ApiResult<Json<ActionResult>> {
    let config = crate::settings::documents_config();
    let publisher = optional_document_publisher(&config);
    let source = optional_response_source(&config);
    let data_dir = state.data_dir();
    let result = with_conn_api(state, move |conn| {
        record(conn).map_err(|e| not_found_because(e, "document_not_found"))?;
        let mut warnings = republish_after_change(
            conn,
            id,
            &company_name(conn),
            publisher.as_ref(),
            source.as_ref(),
        );
        if let Some(closing) = closing {
            warnings.extend(notify_ccs_configured(
                conn,
                id,
                &company_name(conn),
                closing,
                &config,
            ));
        }
        warnings.extend(super::deliver_notices(conn));
        Ok(ActionResult::after_commit(conn, &data_dir, id, warnings))
    })
    .await?;
    Ok(Json(result))
}

/// `POST /api/documents/{id}/accept` — record an acceptance given outside the
/// published page.
async fn accept(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<i64>,
    ApiJson(request): ApiJson<AcceptRequest>,
) -> ApiResult<Json<ActionResult>> {
    let date = response_date(request.date)?;
    record_and_republish(&state, id, None, move |conn| {
        record_manual_accept(conn, id, &request.name, request.title.as_deref(), &date)
    })
    .await
}

/// `POST /api/documents/{id}/request-changes` — record a change request given
/// outside the published page.
async fn request_changes(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<i64>,
    ApiJson(request): ApiJson<RequestChangesRequest>,
) -> ApiResult<Json<ActionResult>> {
    let date = response_date(request.date)?;
    record_and_republish(&state, id, None, move |conn| {
        record_manual_change_request(conn, id, &request.name, &request.note, &date)
    })
    .await
}

/// `POST /api/documents/{id}/decline` — record that the client declined.
async fn decline(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<i64>,
    ApiJson(request): ApiJson<DeclineRequest>,
) -> ApiResult<Json<ActionResult>> {
    let date = response_date(request.date)?;
    record_and_republish(&state, id, Some(CcClosing::Declined), move |conn| {
        record_decline(conn, id, request.note.as_deref(), &date)
    })
    .await
}

/// `POST /api/documents/{id}/countersign` — countersign an accepted document.
/// The countersignature commits first; the signing record, the republished
/// pages and the signed-copy emails follow best-effort, and what could not be
/// done comes back as `warnings`.
async fn countersign(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<i64>,
    ApiJson(request): ApiJson<AcceptRequest>,
) -> ApiResult<Json<ActionResult>> {
    let date = response_date(request.date)?;
    let config = crate::settings::documents_config();
    let result = with_conn_api(&state, {
        let state = state.clone();
        move |conn| {
            record_countersign(conn, id, &request.name, request.title.as_deref(), &date)
                .map_err(|e| not_found_because(e, "document_not_found"))?;
            let warnings = complete_execution_configured(
                conn,
                &state.data_dir(),
                id,
                &company_name(conn),
                &config,
            );
            Ok(ActionResult::after_commit(
                conn,
                &state.data_dir(),
                id,
                warnings,
            ))
        }
    })
    .await?;
    Ok(Json(result))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RepublishRequest {}

/// The document after its signing record was regenerated. `published` is
/// whether everything regenerated reached the public bucket: the record, and
/// the executed copy when one was made; `executedCopyPublished` is the copy
/// alone.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SigningRecordResult {
    #[serde(flatten)]
    result: ActionResult,
    published: bool,
    executed_copy_published: bool,
}

/// `POST /api/documents/{id}/signing-record` — regenerate an executed
/// document's signing record, keep it, and republish it and the pages linking
/// it. Nobody is emailed; what could not be published comes back as
/// `warnings`.
async fn republish_signing_record(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<i64>,
    ApiJson(RepublishRequest {}): ApiJson<RepublishRequest>,
) -> ApiResult<Json<SigningRecordResult>> {
    let config = crate::settings::documents_config();
    let result = with_conn_api(&state, {
        let state = state.clone();
        move |conn| {
            get_document(conn, id).map_err(|e| not_found_because(e, "document_not_found"))?;
            let regenerated = regenerate_signing_record_configured(
                conn,
                &state.data_dir(),
                id,
                &company_name(conn),
                &config,
            )
            .map_err(|e| match e {
                NigelError::Invalid(message) if message == PDF_UNAVAILABLE => {
                    ApiError::feature_disabled(message)
                }
                other => other.into(),
            })?;
            Ok(SigningRecordResult {
                published: regenerated.fully_published(),
                executed_copy_published: regenerated.executed_published,
                result: ActionResult::after_commit(
                    conn,
                    &state.data_dir(),
                    id,
                    regenerated.warnings,
                ),
            })
        }
    })
    .await?;
    Ok(Json(result))
}

/// Who withdrawing a document would email.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WithdrawRecipients {
    recipients: Vec<Addressee>,
    /// Why nobody would be emailed, when `recipients` is empty.
    #[serde(skip_serializing_if = "Option::is_none")]
    nobody: Option<&'static str>,
    /// How the signer's and collaborators' emails open, unless a message
    /// replaces it. Each person copied is greeted by name.
    opening: String,
    /// Shown beside the note field once a note is typed: a saved template
    /// that would leave it out.
    #[serde(skip_serializing_if = "Option::is_none")]
    note_caution: Option<String>,
}

/// `GET /api/documents/{id}/withdraw-recipients` — who a withdrawal would
/// email, for the confirmation to name before anything is done: everyone on
/// the latest sent version, or nobody when no version was sent.
async fn withdraw_recipients(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<i64>,
) -> ApiResult<Json<WithdrawRecipients>> {
    let result = with_conn_api(&state, move |conn| {
        get_document(conn, id).map_err(|e| not_found_because(e, "document_not_found"))?;
        let recipients = withdrawal_addressees(conn, id)?;
        let nobody = recipients
            .is_empty()
            .then_some("Nobody will be emailed: it was never sent.");
        let note_caution = (!recipients.is_empty())
            .then(|| {
                note_caution(
                    conn,
                    &[EmailKind::DocumentWithdrawn, EmailKind::CcWithdrawn],
                )
            })
            .flatten();
        Ok(WithdrawRecipients {
            recipients,
            nobody,
            opening: Opening::Plain.describe(),
            note_caution,
        })
    })
    .await?;
    Ok(Json(result))
}

/// `POST /api/documents/{id}/withdraw` — fetch the online responses, replace
/// every published page with a withdrawn notice, then email everyone on the
/// latest sent version unless `email` is `false`. The withdrawal stands
/// whatever the teardown and the emails do; what the teardown could not remove
/// comes back as `warnings`, and who was and was not emailed as `emails`.
async fn withdraw(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<i64>,
    ApiJson(request): ApiJson<CancelRequest>,
) -> ApiResult<Json<ActionResult>> {
    let today = crate::clock::today();
    let config = crate::settings::documents_config();
    let publisher = optional_document_publisher(&config);
    let source = optional_response_source(&config);
    let data_dir = state.data_dir();
    let result = with_conn_api(&state, move |conn| {
        let company = company_name(conn);
        let mailer = document_mailer_setup(&config, &company);
        withdraw_with(
            conn,
            &data_dir,
            id,
            &today,
            &company,
            &request,
            publisher.as_ref(),
            source.as_ref(),
            mailer.as_ref().map(|(mail, _)| mail),
        )
    })
    .await?;
    Ok(Json(result))
}

/// The withdrawal with its collaborators passed in, so it is tested with
/// fakes.
#[allow(clippy::too_many_arguments)]
fn withdraw_with<P: DocumentPublisher, R: ResponseSource, M: Mailer>(
    conn: &Connection,
    data_dir: &Path,
    id: i64,
    today: &str,
    company: &str,
    request: &CancelRequest,
    publisher: Option<&P>,
    source: Option<&R>,
    mailer: std::result::Result<&M, &Unavailable>,
) -> ApiResult<ActionResult> {
    get_document(conn, id).map_err(|e| not_found_because(e, "document_not_found"))?;
    // The email's words and its audience are checked before anything is
    // committed.
    let note = clean_cancel_note(request.note.as_deref())?;
    let opening = Opening::from_request(request.message.as_deref(), GreetingKind::Document)?;
    let audience = withdrawal_audience(conn, id)?;
    if request.emails() {
        if let Some(expected) = &request.expected {
            let now = audience
                .as_ref()
                .map(|a| a.addressees())
                .unwrap_or_default();
            ensure_shown(expected, &now)?;
        }
    }
    let check = check_before_withdrawal(conn, id, company, source, publisher)?;
    let unrecorded = match &check {
        ResponseCheck::Unrecorded(lines) => lines.clone(),
        _ => Vec::new(),
    };
    let check = check
        .or_refuse(
            id,
            request.skip_response_check,
            "send \"skipResponseCheck\": true to withdraw it anyway",
        )
        .map_err(|e| {
            ApiError::conflict(
                e.to_string(),
                serde_json::json!({
                    "reason": "document_responses_unchecked",
                    "unrecorded": unrecorded,
                }),
            )
        })?;
    let warnings = withdraw_with_teardown(conn, id, today, company, publisher, source)
        .map_err(|e| not_found_because(e, "document_not_found"))?;
    let had_people = audience
        .as_ref()
        .is_some_and(|a| !a.addressees().is_empty());
    let mut emails = if request.emails() {
        notify_withdrawal(
            conn,
            id,
            audience.as_ref(),
            &WithdrawalWords {
                company,
                greeting: opening.as_greeting(),
                note: note.as_deref(),
                responses_checked: check.checked(),
            },
            publisher,
            mailer,
        )
    } else {
        CancellationEmails::skipped(had_people)
    };
    if !emails.emailed.is_empty() {
        if note.is_some() {
            emails.notes.extend(note_caution(
                conn,
                &[EmailKind::DocumentWithdrawn, EmailKind::CcWithdrawn],
            ));
        }
        if !check.checked() {
            emails.notes.extend(response_caution(conn));
        }
    }
    let mut result = ActionResult::after_commit(conn, data_dir, id, warnings);
    result.warnings.splice(0..0, check.recorded());
    result.emails = Some(emails);
    Ok(result)
}

// ---------------------------------------------------------------------------
// Sync
// ---------------------------------------------------------------------------

/// How long a sync request may spend at R2 in total. Documents the budget did
/// not reach come back as failures, and a second call picks up where this one
/// stopped.
const SYNC_BUDGET: Duration = Duration::from_secs(60);

const SYNC_KEYS: [&str; 4] = [
    "r2_account_id",
    "r2_access_key",
    "r2_secret_key",
    "r2_private_bucket",
];

/// The refusal an unconfigured sync gets, naming key names only.
fn sync_not_configured() -> ApiError {
    ApiError::conflict(
        format!(
            "Document sync is not configured: set {} (in settings.json or the matching NIGEL_ env var)",
            SYNC_KEYS.join(", ")
        ),
        serde_json::json!({
            "reason": "sync_not_configured",
            "step": DocumentSendStep::Config.as_str(),
            "missing": SYNC_KEYS,
        }),
    )
}

/// `POST /api/documents/sync` — fetch the responses signers left online and
/// record them.
/// A document sync's report, plus the operator notices it could not email.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DocumentSyncResult {
    #[serde(flatten)]
    report: DocumentSyncReport,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    notice_warnings: Vec<String>,
}

async fn sync(State(state): State<AppState>) -> ApiResult<Json<DocumentSyncResult>> {
    let config = crate::settings::documents_config();
    if !crate::settings::documents_status(&config).sync_configured {
        return Err(sync_not_configured());
    }
    let publisher = optional_document_publisher(&config);
    let Some(source) = optional_response_source(&config) else {
        return Err(sync_not_configured());
    };
    let result = with_conn_api(&state, move |conn| {
        let report = sync_with(conn, &company_name(conn), &source, publisher.as_ref())?;
        Ok(DocumentSyncResult {
            report,
            notice_warnings: super::deliver_notices(conn),
        })
    })
    .await?;
    Ok(Json(result))
}

/// Sync with its response source and publisher passed in, so a test drives the route's
/// orchestration over fakes. Per-document failures ride back in the report; only
/// a run where every document it reached failed is an error.
fn sync_with<R: ResponseSource, P: DocumentPublisher>(
    conn: &Connection,
    company: &str,
    source: &R,
    publisher: Option<&P>,
) -> ApiResult<DocumentSyncReport> {
    sync_documents(
        conn,
        company,
        source,
        publisher,
        Some(Instant::now() + SYNC_BUDGET),
    )
    .map_err(|err| match err {
        NigelError::Other(message) => ApiError::new(ApiErrorCode::UpstreamFailed, message)
            .with_details(serde_json::json!({ "service": "r2" })),
        local => ApiError::from(local),
    })
}

// ---------------------------------------------------------------------------
// Preview
// ---------------------------------------------------------------------------

/// The signer's page for the latest version, rendered through the functions a
/// send publishes through, with the PDF link pointed at the preview route.
fn render_preview(conn: &Connection, id: i64) -> ApiResult<String> {
    let document =
        get_document(conn, id).map_err(|e| not_found_because(e, "document_not_found"))?;
    let version = latest_version(conn, id)?;
    let client = get_client(conn, document.client_id)
        .map_err(|e| not_found_because(e, "client_not_found"))?;
    let company = crate::invoicing::wiring::company_name(conn);
    let response_url = crate::settings::documents_config().document_response_url;
    let pdf_href = format!("/api/documents/{id}/preview.pdf");
    let logo = crate::documents::send::page_logo_src(conn, None);
    let stand_ins = preview_recipients(conn, document.client_id);
    let ctx = PageContext {
        company: &company,
        client_name: &client.name,
        kind: &document.kind,
        title: &document.title,
        token: &document.token,
        version: version.number,
        checksum: &version.checksum,
        pdf_href: &pdf_href,
        logo_src: logo.as_deref(),
        signer: &stand_ins[0].2,
        cc: &[],
    };
    let (label, role, name) = &stand_ins[0];
    let signer = PageRecipient {
        token: label,
        role: *role,
        name,
    };
    Ok(render_recipient_page(
        &ctx,
        &signer,
        &PageState::Open {
            response_url: response_url.as_deref(),
        },
    ))
}

async fn preview_html(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<i64>,
) -> ApiResult<Response> {
    let html = with_conn_api(&state, move |conn| render_preview(conn, id)).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CONTENT_SECURITY_POLICY, "sandbox"),
            (header::X_FRAME_OPTIONS, "SAMEORIGIN"),
        ],
        html,
    )
        .into_response())
}

async fn preview_pdf(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<i64>,
) -> ApiResult<Response> {
    let (bytes, filename) = with_conn_api(&state, {
        let state = state.clone();
        move |conn| {
            let document =
                get_document(conn, id).map_err(|e| not_found_because(e, "document_not_found"))?;
            let version = latest_version(conn, id)?;
            let bytes = read_version_pdf(&state.data_dir(), &version)?;
            Ok((bytes, attachment_name(&document.title, version.number)))
        }
    })
    .await?;

    Ok((
        [
            (header::CONTENT_TYPE, "application/pdf".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("inline; filename=\"{filename}\""),
            ),
        ],
        Body::from(bytes),
    )
        .into_response())
}

/// `GET /api/documents/{id}/signing-record.pdf` — the executed version's
/// signing record: the copy kept beside the version's PDF, generated and kept
/// first when there is none yet.
async fn signing_record_pdf(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<i64>,
) -> ApiResult<Response> {
    let record = with_conn_api(&state, {
        let state = state.clone();
        move |conn| {
            get_document(conn, id).map_err(|e| not_found_because(e, "document_not_found"))?;
            let data_dir = state.data_dir();
            if let Some(record) = read_signing_record(conn, &data_dir, id)? {
                return Ok(record);
            }
            generate_signing_record(conn, &data_dir, id, &company_name(conn))?
                .map(|r| KeptRecord {
                    version: r.version,
                    filename: r.filename,
                    bytes: r.bytes,
                })
                .ok_or_else(|| ApiError::feature_disabled(PDF_UNAVAILABLE))
        }
    })
    .await?;

    Ok((
        [
            (header::CONTENT_TYPE, "application/pdf".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("inline; filename=\"{}\"", record.filename),
            ),
        ],
        Body::from(record.bytes),
    )
        .into_response())
}

/// `GET /api/documents/{id}/executed.pdf` — the executed version's executed
/// copy: the signed PDF with the full signing record appended. The copy kept at
/// countersign when there is one; otherwise the signed PDF merged in memory
/// with the kept record, writing nothing; otherwise, when no record was ever
/// kept, the record and copy are generated and kept first.
async fn executed_copy_pdf(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<i64>,
) -> ApiResult<Response> {
    let unavailable = |why: String| -> ApiError {
        crate::error::NigelError::Conflict {
            code: "executed_copy_unavailable",
            message: format!("No executed copy could be made, because {why}."),
        }
        .into()
    };
    let copy = with_conn_api(&state, {
        let state = state.clone();
        move |conn| {
            get_document(conn, id).map_err(|e| not_found_because(e, "document_not_found"))?;
            let data_dir = state.data_dir();
            if let Some(copy) = read_executed_copy(conn, &data_dir, id)? {
                return Ok(copy);
            }
            if let Some(record) = read_signing_record(conn, &data_dir, id)? {
                return match merge_kept_record(conn, &data_dir, id, &record)? {
                    Some(Ok(copy)) => Ok(copy),
                    Some(Err(why)) => Err(unavailable(why)),
                    None => Err(ApiError::feature_disabled(PDF_UNAVAILABLE)),
                };
            }
            let record = generate_signing_record(conn, &data_dir, id, &company_name(conn))?
                .ok_or_else(|| ApiError::feature_disabled(PDF_UNAVAILABLE))?;
            match record.executed {
                Ok(copy) => Ok(KeptRecord {
                    version: record.version,
                    filename: copy.filename,
                    bytes: copy.bytes,
                }),
                Err(why) => Err(unavailable(why)),
            }
        }
    })
    .await?;

    Ok((
        [
            (header::CONTENT_TYPE, "application/pdf".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("inline; filename=\"{}\"", copy.filename),
            ),
        ],
        Body::from(copy.bytes),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use crate::documents::testing::{
        fixture_pdf, sent_document_with_fakes, FakeDocumentPublisher, FakeMailer,
        FakeResponseSource,
    };
    use crate::server::testutil::*;
    use axum::http::{header, StatusCode};

    fn ids(body: &serde_json::Value) -> Vec<i64> {
        body.as_array()
            .expect("a bare array")
            .iter()
            .map(|row| row["id"].as_i64().unwrap())
            .collect()
    }

    #[tokio::test]
    async fn list_filters_and_404s_an_unknown_client() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let all = ok_json(&app, "/api/documents", &token).await;
        assert_eq!(ids(&all), vec![1], "{all}");
        assert_eq!(all[0]["title"], "Website rebuild");
        assert_eq!(all[0]["kind"], "Proposal");
        assert_eq!(all[0]["clientName"], "Acme Co");
        assert_eq!(all[0]["status"], "draft");
        assert_eq!(all[0]["latestVersion"], 1);

        for (query, expected) in [
            ("clientId=1", vec![1]),
            ("clientId=2", vec![]),
            ("status=draft", vec![1]),
            ("status=sent", vec![]),
            ("kind=Proposal", vec![1]),
            ("kind=Agreement", vec![]),
            ("clientId=1&status=draft&kind=Proposal", vec![1]),
        ] {
            let body = ok_json(&app, &format!("/api/documents?{query}"), &token).await;
            assert_eq!(ids(&body), expected, "{query}: {body}");
        }

        let (status, body) = get_json(&app, "/api/documents?clientId=9999", &token).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "client_not_found");

        let (status, body) = get_json(&app, "/api/documents?clientId=acme", &token).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body["error"]["message"]
                .as_str()
                .unwrap()
                .contains("clientId"),
            "{body}"
        );

        let (status, body) = get_json(&app, "/api/documents?status=signed", &token).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body["error"]["message"]
                .as_str()
                .unwrap()
                .contains("changes_requested"),
            "{body}"
        );
    }

    #[tokio::test]
    async fn an_unknown_document_is_a_404_naming_the_document() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        for uri in [
            "/api/documents/9999",
            "/api/documents/9999/preview",
            "/api/documents/9999/preview.pdf",
        ] {
            let (status, body) = get_json(&app, uri, &token).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}: {body}");
            assert_eq!(
                body["error"]["details"]["reason"], "document_not_found",
                "{uri}"
            );
        }
    }

    #[tokio::test]
    async fn detail_flags_a_version_whose_pdf_is_missing() {
        let _config = TempConfig::new();
        let (dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);
        let body = ok_json(&app, "/api/documents/1", &token).await;
        assert_eq!(body["versions"][0]["fileMissing"], false, "{body}");

        std::fs::remove_file(dir.path().join("documents/1/v1.pdf")).unwrap();
        let body = ok_json(&app, "/api/documents/1", &token).await;
        assert_eq!(body["versions"][0]["fileMissing"], true, "{body}");
    }

    #[tokio::test]
    async fn detail_never_carries_a_token() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);
        let body = ok_json(&app, "/api/documents/1", &token).await;
        let text = body.to_string();
        assert!(body.get("token").is_none());
        assert!(body["versions"][0].get("filePath").is_none());
        let doc_token: String = crate::db::open_connection(&db_path, None)
            .unwrap()
            .query_row("SELECT token FROM documents WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert!(!text.contains(&doc_token));
    }

    #[tokio::test]
    async fn detail_can_flags_are_the_guards_called() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let body = ok_json(&app, "/api/documents/1", &token).await;
        assert_eq!(body["status"], "draft", "{body}");
        assert_eq!(body["clientName"], "Acme Co", "{body}");
        assert_eq!(body["versions"][0]["number"], 1, "{body}");
        for (flag, expected) in [
            ("canEdit", true),
            ("canSend", true),
            ("canWithdraw", true),
            ("canRevise", false),
            ("canAccept", false),
            ("canRequestChanges", false),
            ("canDecline", false),
            ("canCountersign", false),
        ] {
            assert_eq!(body[flag], expected, "{flag}: {body}");
        }

        let conn = crate::db::open_connection(&db_path, None).unwrap();
        crate::invoicing::clients::archive_client(&conn, 1, "2026-10-05").unwrap();
        drop(conn);
        let archived = ok_json(&app, "/api/documents/1", &token).await;
        assert_eq!(archived["canSend"], false, "{archived}");
        assert_eq!(archived["canEdit"], true, "{archived}");
    }

    #[tokio::test]
    async fn kinds_lists_only_active_kinds() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let names = |body: &serde_json::Value| -> Vec<String> {
            body.as_array()
                .unwrap()
                .iter()
                .map(|k| k["name"].as_str().unwrap().to_string())
                .collect()
        };
        let body = ok_json(&app, "/api/document-kinds", &token).await;
        assert_eq!(
            names(&body),
            ["Proposal", "Estimate", "Agreement"],
            "{body}"
        );

        let conn = crate::db::open_connection(&db_path, None).unwrap();
        let estimate = body[1]["id"].as_i64().unwrap();
        crate::documents::kinds::deactivate_kind(&conn, estimate).unwrap();
        drop(conn);

        let body = ok_json(&app, "/api/document-kinds", &token).await;
        assert_eq!(names(&body), ["Proposal", "Agreement"], "{body}");
        assert_eq!(body[0]["active"], true, "{body}");
    }

    #[tokio::test]
    async fn a_deactivated_kind_is_listed_on_request_and_can_be_reactivated() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let conn = crate::db::open_connection(&db_path, None).unwrap();
        let estimate = crate::documents::kinds::list_kinds(&conn, false).unwrap()[1].id;
        crate::documents::kinds::deactivate_kind(&conn, estimate).unwrap();
        drop(conn);

        let all = ok_json(&app, "/api/document-kinds?includeInactive=true", &token).await;
        assert_eq!(all.as_array().unwrap().len(), 3, "{all}");
        assert_eq!(all[1]["active"], false, "{all}");
        let (status, body) =
            get_json(&app, "/api/document-kinds?includeInactive=maybe", &token).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

        let path = format!("/api/document-kinds/{estimate}/reactivate");
        let (status, body) = post_json(&app, &path, &token, &serde_json::json!({})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            (body["name"].as_str(), body["active"].as_bool()),
            (Some("Estimate"), Some(true)),
            "{body}"
        );

        let (status, body) = post_json(&app, &path, &token, &serde_json::json!({})).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(
            body["error"]["details"]["reason"], "already_active",
            "{body}"
        );

        let (status, body) = post_json(
            &app,
            "/api/document-kinds/9999/reactivate",
            &token,
            &serde_json::json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(
            body["error"]["details"]["reason"], "kind_not_found",
            "{body}"
        );
    }

    #[tokio::test]
    async fn preview_is_sandboxed_and_names_the_pdf_route() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let response = get_response(&app, "/api/documents/1/preview", &token).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(content_type(&response), "text/html; charset=utf-8");
        assert_eq!(
            header_str(&response, header::CONTENT_SECURITY_POLICY),
            "sandbox"
        );
        assert_eq!(header_str(&response, header::X_FRAME_OPTIONS), "SAMEORIGIN");
        let html = body_string(response).await;
        assert!(
            html.contains("href=\"/api/documents/1/preview.pdf\""),
            "{html}"
        );
        assert!(html.contains("Website rebuild"), "{html}");
        assert!(html.contains("Acme Co"), "{html}");
    }

    #[tokio::test]
    async fn preview_pdf_answers_the_filed_bytes() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let response = get_response(&app, "/api/documents/1/preview.pdf", &token).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(content_type(&response), "application/pdf");
        assert_eq!(
            header_str(&response, header::CONTENT_DISPOSITION),
            "inline; filename=\"Website-rebuild-v1.pdf\""
        );
        assert_eq!(body_bytes(response).await, fixture_pdf("seed"));
    }

    #[tokio::test]
    async fn a_sent_document_carries_page_urls_but_no_token_field() {
        let _config = TempConfig::new();
        let mut settings = crate::settings::load_settings();
        settings.public_base_url = Some("https://billing.example.test/i".to_string());
        crate::settings::save_settings(&settings).expect("settings");
        let (_dir, db_path) = seeded_db();
        let conn = crate::db::open_connection(&db_path, None).unwrap();
        let (id, _, _) = sent_document_with_fakes(&conn, db_path.parent().unwrap());
        drop(conn);
        let (app, token) = app_for(&db_path);
        let body = ok_json(&app, &format!("/api/documents/{id}"), &token).await;
        let recipient = &body["versions"][0]["recipients"][0];
        assert!(body.get("token").is_none() && recipient.get("token").is_none());
        assert!(recipient["pageUrl"]
            .as_str()
            .unwrap()
            .ends_with("/index.html"));
        assert!(recipient["pageUrl"]
            .as_str()
            .unwrap()
            .starts_with("https://billing.example.test/d/"));
        assert_eq!(body["status"], "sent", "{body}");
        assert_eq!(body["canSend"], false, "{body}");
        assert_eq!(body["canRevise"], true, "{body}");
    }

    fn new_pdf() -> Vec<u8> {
        fixture_pdf("filed over http")
    }

    async fn file_over_http(
        app: &axum::Router,
        token: &str,
        filename: &str,
        bytes: &[u8],
    ) -> (StatusCode, serde_json::Value) {
        post_multipart(
            app,
            "/api/documents",
            token,
            &[
                ("clientId", "1"),
                ("kind", "Estimate"),
                ("title", "Phase two"),
            ],
            Some((filename, bytes)),
        )
        .await
    }

    #[tokio::test]
    async fn an_unknown_kind_is_a_404_naming_the_kind_on_filing_and_patch() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, body) = post_multipart(
            &app,
            "/api/documents",
            &token,
            &[("clientId", "1"), ("kind", "Memo"), ("title", "Phase two")],
            Some(("phase two.pdf", &new_pdf())),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "kind_not_found");

        let (status, body) = patch_json(
            &app,
            "/api/documents/1",
            &token,
            &serde_json::json!({ "kind": "Memo" }),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "kind_not_found");
    }

    fn sent_document(db_path: &std::path::Path) -> i64 {
        let conn = crate::db::open_connection(db_path, None).unwrap();
        let (id, _, _) = sent_document_with_fakes(&conn, db_path.parent().unwrap());
        id
    }

    #[tokio::test]
    async fn filing_a_pdf_answers_the_draft_detail() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, body) = file_over_http(&app, &token, "phase two.pdf", &new_pdf()).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["id"], 2, "{body}");
        assert_eq!(body["title"], "Phase two", "{body}");
        assert_eq!(body["kind"], "Estimate", "{body}");
        assert_eq!(body["clientName"], "Acme Co", "{body}");
        assert_eq!(body["status"], "draft", "{body}");
        assert_eq!(body["canEdit"], true, "{body}");
        assert_eq!(body["versions"][0]["number"], 1, "{body}");

        let response = get_response(&app, "/api/documents/2/preview.pdf", &token).await;
        assert_eq!(body_bytes(response).await, new_pdf());
    }

    #[tokio::test]
    async fn a_document_upload_named_pdf_holding_html_is_a_400() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);
        let (status, json) = post_multipart(
            &app,
            "/api/documents",
            &token,
            &[("clientId", "1"), ("kind", "Proposal"), ("title", "Fake")],
            Some(("fake.pdf", b"<html>%PDF-1.7</html>")),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{json}");
        assert!(json["error"]["message"]
            .as_str()
            .unwrap()
            .contains("not a valid PDF"));
    }

    #[tokio::test]
    async fn a_document_upload_with_a_csv_name_is_a_400() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, body) = file_over_http(&app, &token, "march.csv", &new_pdf()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body["error"]["message"].as_str().unwrap().contains(".pdf"),
            "{body}"
        );
        let all = ok_json(&app, "/api/documents", &token).await;
        assert_eq!(ids(&all), vec![1], "{all}");
    }

    #[tokio::test]
    async fn filing_the_same_pdf_twice_is_a_409_naming_the_document() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, body) = file_over_http(&app, &token, "again.pdf", &fixture_pdf("seed")).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "duplicate_document");
        assert!(
            body["error"]["message"]
                .as_str()
                .unwrap()
                .contains("document #1"),
            "{body}"
        );
    }

    #[tokio::test]
    async fn filing_for_an_archived_client_is_a_409_client_archived() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = crate::db::open_connection(&db_path, None).unwrap();
        crate::invoicing::clients::archive_client(&conn, 1, "2026-10-05").unwrap();
        drop(conn);
        let (app, token) = app_for(&db_path);

        let (status, body) = file_over_http(&app, &token, "phase two.pdf", &new_pdf()).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "client_archived");
    }

    #[tokio::test]
    async fn the_spool_is_empty_after_filing() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);
        let spool = crate::server::uploads::uploads_dir(&db_path);

        let (status, body) = file_over_http(&app, &token, "phase two.pdf", &new_pdf()).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(std::fs::read_dir(&spool).unwrap().count(), 0);

        let (status, body) = file_over_http(&app, &token, "again.pdf", &new_pdf()).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(std::fs::read_dir(&spool).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn patch_outside_draft_is_a_409_with_the_data_layer_sentence() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let sent = sent_document(&db_path);
        let (app, token) = app_for(&db_path);

        let (status, body) = patch_json(
            &app,
            "/api/documents/1",
            &token,
            &serde_json::json!({ "title": "Website rebuild, phase one", "kind": "Agreement" }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["title"], "Website rebuild, phase one", "{body}");
        assert_eq!(body["kind"], "Agreement", "{body}");

        let (status, body) = patch_json(
            &app,
            "/api/documents/1",
            &token,
            &serde_json::json!({ "status": "sent" }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

        let (status, body) = patch_json(
            &app,
            &format!("/api/documents/{sent}"),
            &token,
            &serde_json::json!({ "title": "X" }),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        let expected = crate::documents::guards::ensure_allowed(
            sent,
            crate::documents::model::DocumentStatus::Sent,
            crate::documents::guards::Action::Edit,
        )
        .unwrap_err()
        .to_string();
        assert_eq!(body["error"]["message"], expected, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "document_wrong_state");
    }

    #[tokio::test]
    async fn revise_from_draft_is_a_409_document_wrong_state() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, body) = post_multipart(
            &app,
            "/api/documents/1/revise",
            &token,
            &[],
            Some(("v2.pdf", &new_pdf())),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "document_wrong_state");
    }

    #[tokio::test]
    async fn revising_a_sent_document_answers_the_new_version_with_warnings_as_data() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let sent = sent_document(&db_path);
        let (app, token) = app_for(&db_path);
        let uri = format!("/api/documents/{sent}/revise");

        let (status, body) =
            post_multipart(&app, &uri, &token, &[], Some(("v2.pdf", b"<html></html>"))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

        let (status, body) =
            post_multipart(&app, &uri, &token, &[], Some(("v2.pdf", &new_pdf()))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["id"], sent, "{body}");
        assert_eq!(body["versions"].as_array().unwrap().len(), 2, "{body}");
        assert_eq!(body["versions"][1]["number"], 2, "{body}");
        assert!(
            !body["warnings"].as_array().expect("warnings").is_empty(),
            "no publisher is configured, so the republish warns: {body}"
        );
        assert_eq!(
            std::fs::read_dir(crate::server::uploads::uploads_dir(&db_path))
                .unwrap()
                .count(),
            0
        );
    }

    #[tokio::test]
    async fn replacing_a_drafts_pdf_answers_the_detail_with_the_new_file() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);
        let before = ok_json(&app, "/api/documents/1", &token).await;
        assert_eq!(before["canReplace"], true, "{before}");

        let (status, body) = post_multipart(
            &app,
            "/api/documents/1/replace",
            &token,
            &[],
            Some(("corrected.pdf", &new_pdf())),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["status"], "draft", "{body}");
        assert_eq!(body["title"], before["title"], "{body}");
        assert_eq!(body["kind"], before["kind"], "{body}");
        assert_eq!(body["versions"].as_array().unwrap().len(), 1, "{body}");
        assert_ne!(
            body["versions"][0]["checksum"], before["versions"][0]["checksum"],
            "{body}"
        );
        let response = get_response(&app, "/api/documents/1/preview.pdf", &token).await;
        assert_eq!(body_bytes(response).await, new_pdf());
        assert_eq!(
            std::fs::read_dir(crate::server::uploads::uploads_dir(&db_path))
                .unwrap()
                .count(),
            0
        );
    }

    #[tokio::test]
    async fn replacing_with_a_bad_pdf_is_a_400_and_the_draft_is_unchanged() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);
        let before = ok_json(&app, "/api/documents/1", &token).await;

        let (status, body) = post_multipart(
            &app,
            "/api/documents/1/replace",
            &token,
            &[],
            Some(("fake.pdf", b"<html>%PDF-1.7</html>")),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let after = ok_json(&app, "/api/documents/1", &token).await;
        assert_eq!(after["versions"], before["versions"]);
    }

    #[tokio::test]
    async fn replacing_on_a_sent_document_is_a_409_pointing_to_revise() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let sent = sent_document(&db_path);
        let (app, token) = app_for(&db_path);
        let detail = ok_json(&app, &format!("/api/documents/{sent}"), &token).await;
        assert_eq!(detail["canReplace"], false, "{detail}");

        let (status, body) = post_multipart(
            &app,
            &format!("/api/documents/{sent}/replace"),
            &token,
            &[],
            Some(("late.pdf", &new_pdf())),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "version_sent", "{body}");
        assert!(body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("document revise"));
    }

    #[tokio::test]
    async fn the_multipart_routes_are_locked_with_the_database() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        encrypt(&db_path);
        let (app, token) = app_for(&db_path);

        for uri in [
            "/api/documents",
            "/api/documents/1/revise",
            "/api/documents/1/replace",
        ] {
            let (status, body) = post_multipart(
                &app,
                uri,
                &token,
                &[("clientId", "1"), ("kind", "Proposal"), ("title", "X")],
                Some(("x.pdf", &new_pdf())),
            )
            .await;
            assert_eq!(status, StatusCode::LOCKED, "{uri}: {body}");
            assert_eq!(body["error"]["code"], "locked", "{uri}");
        }
    }

    fn send_request(collaborators: &[(&str, &str)]) -> super::SendRequest {
        super::SendRequest {
            confirm: true,
            signer: Some(super::SendRecipient {
                name: "Pat Example".into(),
                email: "pat@acme.test".into(),
            }),
            collaborators: collaborators
                .iter()
                .map(|(name, email)| super::SendRecipient {
                    name: (*name).into(),
                    email: (*email).into(),
                })
                .collect(),
            cc: None,
            checksum: None,
            greeting: None,
        }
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
            let (status, json) = post_json(&app, "/api/documents/1/send", &token, &body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {json}");
            assert_eq!(json["error"]["details"]["reason"], "confirmation_required");
            assert_eq!(
                json["error"]["message"],
                "Sending a document requires an explicit confirmation: post {\"confirm\": true}."
            );
        }

        let detail = ok_json(&app, "/api/documents/1", &token).await;
        assert_eq!(detail["status"], "draft", "{detail}");
    }

    #[tokio::test]
    async fn send_with_no_configuration_is_a_409_naming_the_missing_keys() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, json) = post_json(
            &app,
            "/api/documents/1/send",
            &token,
            &serde_json::json!({ "confirm": true }),
        )
        .await;

        assert_eq!(status, StatusCode::CONFLICT, "{json}");
        let details = &json["error"]["details"];
        assert_eq!(details["reason"], "send_not_configured", "{json}");
        assert_eq!(details["step"], "config", "{json}");
        let missing = details["missing"]
            .as_array()
            .expect("the missing key names");
        assert_eq!(missing.len(), 9, "{json}");
        for key in ["mailgun_api_key", "r2_private_bucket", "documents_base_url"] {
            assert!(missing.contains(&serde_json::json!(key)), "{key}: {json}");
        }
        let detail = ok_json(&app, "/api/documents/1", &token).await;
        assert_eq!(detail["status"], "draft", "{detail}");
    }

    #[test]
    fn send_with_copies_the_named_ccs_and_the_detail_lists_them_without_a_token() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = crate::db::open_connection(&db_path, None).unwrap();
        let (publisher, mailer, source) = (
            FakeDocumentPublisher::default(),
            FakeMailer::default(),
            FakeResponseSource::default(),
        );
        let mut request = send_request(&[]);
        request.cc = Some(vec![super::SendRecipient {
            name: "Alex Example".into(),
            email: "alex@acme.test".into(),
        }]);
        let result = super::send_with(
            &conn,
            db_path.parent().unwrap(),
            1,
            request,
            "Initech",
            Some("https://docs.example.test/d/respond"),
            "2026-10-05",
            &publisher,
            &mailer,
            &source,
        )
        .expect("sends");
        let json = serde_json::to_value(&result).expect("serializes");
        let links = json["links"].as_array().expect("links");
        assert_eq!(links[1]["role"], "cc", "{json}");
        assert_eq!(links[1]["email"], "alex@acme.test");
        let ccs = &json["document"]["versions"][0]["ccs"];
        assert_eq!(ccs.as_array().map(Vec::len), Some(1), "{json}");
        assert_eq!(ccs[0]["role"], "cc");
        assert_eq!(ccs[0]["name"], "Alex Example");
        assert!(ccs[0].get("token").is_none(), "{json}");
        assert_eq!(
            json["document"]["versions"][0]["recipients"]
                .as_array()
                .map(Vec::len),
            Some(1),
            "a CC is not a recipient who responds"
        );
        assert_eq!(mailer.sent.borrow().len(), 2);
    }

    #[test]
    fn the_detail_lists_each_versions_reminders() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = crate::db::open_connection(&db_path, None).unwrap();
        let (publisher, source) = (
            FakeDocumentPublisher::default(),
            FakeResponseSource::default(),
        );
        super::send_with(
            &conn,
            db_path.parent().unwrap(),
            1,
            send_request(&[]),
            "Initech",
            Some("https://docs.example.test/d/respond"),
            "2026-10-05",
            &publisher,
            &FakeMailer::default(),
            &source,
        )
        .expect("sends");
        crate::documents::remind::send_reminder(
            &conn,
            1,
            &crate::documents::remind::ReminderContext {
                company: "Initech",
                documents_base: FakeDocumentPublisher::BASE,
                today: "2026-10-12",
                greeting: None,
            },
            &FakeMailer::default(),
        )
        .expect("reminds");
        let detail = super::detail_for(&conn, db_path.parent().unwrap(), 1).expect("detail");
        let json = serde_json::to_value(&detail).expect("serializes");
        let reminders = &json["versions"][0]["reminders"];
        assert_eq!(reminders.as_array().map(Vec::len), Some(1), "{json}");
        assert_eq!(reminders[0]["role"], "signer");
        assert_eq!(reminders[0]["sentAt"], "2026-10-12");
    }

    #[test]
    fn send_with_refuses_more_than_ten_ccs_with_a_400_and_emails_nobody() {
        use axum::response::IntoResponse;
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = crate::db::open_connection(&db_path, None).unwrap();
        let mailer = FakeMailer::default();
        let mut request = send_request(&[]);
        request.cc = Some(
            (0..=crate::documents::record::MAX_CCS)
                .map(|i| super::SendRecipient {
                    name: format!("CC {i}"),
                    email: format!("cc{i}@acme.test"),
                })
                .collect(),
        );
        let Err(err) = super::send_with(
            &conn,
            db_path.parent().unwrap(),
            1,
            request,
            "Initech",
            Some("https://docs.example.test/d/respond"),
            "2026-10-05",
            &FakeDocumentPublisher::default(),
            &mailer,
            &FakeResponseSource::default(),
        ) else {
            panic!("more than ten CCs is refused");
        };
        assert_eq!(err.into_response().status(), StatusCode::BAD_REQUEST);
        assert!(mailer.sent.borrow().is_empty());
    }

    #[test]
    fn send_with_a_stale_checksum_is_a_409_and_emails_nobody() {
        use axum::response::IntoResponse;
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = crate::db::open_connection(&db_path, None).unwrap();
        let mailer = FakeMailer::default();
        let mut request = send_request(&[]);
        request.checksum = Some(crate::documents::model::checksum_of(b"%PDF-1.7 previewed"));
        let Err(err) = super::send_with(
            &conn,
            db_path.parent().unwrap(),
            1,
            request,
            "Initech",
            Some("https://docs.example.test/d/respond"),
            "2026-10-05",
            &FakeDocumentPublisher::default(),
            &mailer,
            &FakeResponseSource::default(),
        ) else {
            panic!("a send naming another PDF is refused");
        };
        assert_eq!(err.into_response().status(), StatusCode::CONFLICT);
        assert!(mailer.sent.borrow().is_empty());
    }

    #[tokio::test]
    async fn replacing_while_a_send_holds_recipients_is_a_409_send_in_progress() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        {
            let conn = crate::db::open_connection(&db_path, None).unwrap();
            let v = super::latest_version(&conn, 1).unwrap();
            conn.execute(
                "INSERT INTO document_recipients (version_id, role, name, email, token, position)
                 VALUES (?1, 'signer', 'Pat Example', 'pat@acme.test', 'mid-send', 0)",
                [v.id],
            )
            .unwrap();
        }
        let (app, token) = app_for(&db_path);
        let before = ok_json(&app, "/api/documents/1", &token).await;
        let (status, body) = post_multipart(
            &app,
            "/api/documents/1/replace",
            &token,
            &[],
            Some(("corrected.pdf", &new_pdf())),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "send_in_progress");
        assert_eq!(
            body["error"]["message"],
            "Document #1 has a send in progress, so its PDF cannot be replaced."
        );
        let after = ok_json(&app, "/api/documents/1", &token).await;
        assert_eq!(after["versions"], before["versions"]);
    }

    /// A sent document with Alex copied on its latest version.
    fn sent_document_with_a_cc(db_path: &std::path::Path) -> i64 {
        let id = sent_document(db_path);
        let conn = crate::db::open_connection(db_path, None).unwrap();
        let version = super::latest_version(&conn, id).unwrap();
        conn.execute(
            "INSERT INTO document_cc_recipients (version_id, name, email, token)
             VALUES (?1, 'Alex Example', 'alex@cedar.test', 'cc-token')",
            [version.id],
        )
        .unwrap();
        id
    }

    #[tokio::test]
    async fn decline_and_withdraw_turn_to_the_ccs_in_the_same_request() {
        for verb in ["decline", "withdraw"] {
            let _config = TempConfig::new();
            let (_dir, db_path) = seeded_db();
            let id = sent_document_with_a_cc(&db_path);
            let (app, token) = app_for(&db_path);
            let request = match verb {
                "withdraw" => serde_json::json!({ "skipResponseCheck": true }),
                _ => serde_json::json!({}),
            };
            let body = post_ok(
                &app,
                &token,
                &format!("/api/documents/{id}/{verb}"),
                request,
            )
            .await;
            let warnings = body["warnings"].as_array().expect("warnings");
            let in_warnings = warnings.iter().any(|w| {
                w.as_str()
                    .is_some_and(|w| w.contains("Alex Example <alex@cedar.test>"))
            });
            let in_emails = body["emails"]["notEmailed"]
                .as_array()
                .is_some_and(|missed| missed.iter().any(|m| m["email"] == "alex@cedar.test"));
            assert!(
                in_warnings || in_emails,
                "{verb}: with no mailer the CC is named as not told: {body}"
            );
        }
    }

    #[test]
    fn an_absent_cc_carries_the_last_sent_versions_ccs_and_an_empty_one_copies_nobody() {
        let _config = TempConfig::new();
        let (_dir, conn) = crate::documents::testing::test_conn();
        let (id, ..) = crate::documents::testing::sent_document_with_fakes(&conn, _dir.path());
        let document = super::get_document(&conn, id).unwrap();
        let version = super::latest_version(&conn, id).unwrap();
        conn.execute(
            "INSERT INTO document_cc_recipients (version_id, name, email, token)
             VALUES (?1, 'Alex Example', 'alex@cedar.test', 'cc-token')",
            [version.id],
        )
        .unwrap();
        let (carried, _) = super::send_recipients(&conn, &document, None, vec![], None).unwrap();
        assert_eq!(carried.len(), 2);
        assert_eq!(
            (carried[1].role, carried[1].email.as_str()),
            (super::RecipientRole::Cc, "alex@cedar.test")
        );
        let (none, _) =
            super::send_recipients(&conn, &document, None, vec![], Some(vec![])).unwrap();
        assert_eq!(none.len(), 1);
    }

    #[test]
    fn send_with_answers_the_detail_steps_and_links() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = crate::db::open_connection(&db_path, None).unwrap();
        let (publisher, mailer, source) = (
            FakeDocumentPublisher::default(),
            FakeMailer::default(),
            FakeResponseSource::default(),
        );

        let result = super::send_with(
            &conn,
            db_path.parent().unwrap(),
            1,
            send_request(&[("Sam Example", "sam@acme.test")]),
            "Initech",
            Some("https://docs.example.test/d/respond"),
            "2026-10-05",
            &publisher,
            &mailer,
            &source,
        )
        .expect("sends");

        let json = serde_json::to_value(&result).expect("serializes");
        let steps: Vec<&str> = json["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["step"].as_str().unwrap())
            .collect();
        assert_eq!(
            steps,
            ["load", "render", "freeze", "publish", "manifest", "email", "record", "cc"]
        );
        assert!(json["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["outcome"] == "ok"));
        assert_eq!(json["document"]["status"], "sent", "{json}");
        assert_eq!(json["document"]["canSend"], false, "{json}");
        let links = json["links"].as_array().expect("links");
        assert_eq!(links.len(), 2, "{json}");
        assert_eq!(links[0]["role"], "signer");
        assert_eq!(links[0]["email"], "pat@acme.test");
        assert_eq!(links[1]["role"], "collaborator");
        for link in links {
            assert!(
                link["url"].as_str().unwrap().ends_with("/index.html"),
                "{link}"
            );
            assert!(link.get("token").is_none(), "{link}");
        }
        assert_eq!(json["configWarnings"], serde_json::json!([]));
        assert_eq!(json["warnings"], serde_json::json!([]));
        assert_eq!(mailer.sent.borrow().len(), 2);
    }

    /// Mails through a `FakeMailer`, and on the last expected message breaks a
    /// table the detail reads but the record step does not, so the send
    /// commits and only the reload after it fails.
    struct BreakAfterMailer {
        inner: FakeMailer,
        db: rusqlite::Connection,
        break_on: usize,
    }

    impl crate::invoicing::gateway::Mailer for BreakAfterMailer {
        fn send(
            &self,
            mail: &crate::invoicing::gateway::OutgoingMail<'_>,
        ) -> crate::error::Result<()> {
            self.inner.send(mail)?;
            if self.inner.sent.borrow().len() == self.break_on {
                self.db
                    .execute_batch("ALTER TABLE document_change_requests RENAME TO gone")?;
            }
            Ok(())
        }
    }

    #[test]
    fn a_send_whose_reload_fails_still_answers_its_links_with_a_warning() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = crate::db::open_connection(&db_path, None).unwrap();
        let mailer = BreakAfterMailer {
            inner: FakeMailer::default(),
            db: crate::db::open_connection(&db_path, None).unwrap(),
            break_on: 2,
        };

        let result = super::send_with(
            &conn,
            db_path.parent().unwrap(),
            1,
            send_request(&[("Sam Example", "sam@acme.test")]),
            "Initech",
            None,
            "2026-10-05",
            &FakeDocumentPublisher::default(),
            &mailer,
            &FakeResponseSource::default(),
        )
        .expect("the send committed, so it answers success");

        let json = serde_json::to_value(&result).expect("serializes");
        assert_eq!(json["document"], serde_json::Value::Null, "{json}");
        assert_eq!(json["links"].as_array().unwrap().len(), 2, "{json}");
        let warnings = json["warnings"].as_array().unwrap();
        assert!(
            warnings
                .iter()
                .any(|w| w.as_str().unwrap().contains("refresh to see it")),
            "{json}"
        );
        assert_eq!(mailer.inner.sent.borrow().len(), 2);
    }

    #[tokio::test]
    async fn a_mail_failure_is_a_502_naming_mailgun_and_who_was_emailed() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = crate::db::open_connection(&db_path, None).unwrap();
        let mailer = FakeMailer {
            fail_on_call: Some(1),
            ..FakeMailer::default()
        };

        let err = super::send_with(
            &conn,
            db_path.parent().unwrap(),
            1,
            send_request(&[("Sam Example", "sam@acme.test")]),
            "Initech",
            None,
            "2026-10-05",
            &FakeDocumentPublisher::default(),
            &mailer,
            &FakeResponseSource::default(),
        )
        .expect_err("the second email fails");

        let (status, json) = {
            use axum::response::IntoResponse;
            let response = err.into_response();
            let status = response.status();
            (status, json_body(response).await)
        };
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{json}");
        assert_eq!(json["error"]["code"], "upstream_failed", "{json}");
        let details = &json["error"]["details"];
        assert_eq!(details["service"], "mailgun", "{json}");
        assert_eq!(details["step"], "email", "{json}");
        assert_eq!(details["reason"], "send_failed", "{json}");
        assert_eq!(details["emailed"], serde_json::json!(["pat@acme.test"]));
        assert_eq!(
            details["completed"],
            serde_json::json!(["load", "render", "freeze", "publish", "manifest"])
        );
        assert_eq!(details["documentStatus"], "draft", "{json}");
        assert_eq!(details["cleanupWarnings"], serde_json::json!([]));
    }
    #[tokio::test]
    async fn a_send_to_an_unnamed_signer_or_a_malformed_address_is_refused_and_sends_nothing() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = crate::db::open_connection(&db_path, None).unwrap();

        for (body, status_code, reason, needle) in [
            (
                serde_json::json!({ "confirm": true, "signer": { "name": "", "email": "x" } }),
                StatusCode::BAD_REQUEST,
                "bad_request",
                "Invalid recipient address: x",
            ),
            (
                serde_json::json!({ "confirm": true, "signer": { "name": " ", "email": "pat@acme.test" } }),
                StatusCode::CONFLICT,
                "signer_name_required",
                "needs a name",
            ),
            (
                serde_json::json!({
                    "confirm": true,
                    "signer": { "name": "Pat Example", "email": "pat@acme.test" },
                    "collaborators": [{ "name": "Sam Example", "email": "not-an-address" }],
                }),
                StatusCode::BAD_REQUEST,
                "bad_request",
                "not-an-address",
            ),
        ] {
            let (publisher, mailer, source) = (
                FakeDocumentPublisher::default(),
                FakeMailer::default(),
                FakeResponseSource::default(),
            );
            let request: super::SendRequest = serde_json::from_value(body.clone()).unwrap();
            let err = super::send_with(
                &conn,
                db_path.parent().unwrap(),
                1,
                request,
                "Initech",
                None,
                "2026-10-05",
                &publisher,
                &mailer,
                &source,
            )
            .expect_err("refused");
            let (status, json) = {
                use axum::response::IntoResponse;
                let response = err.into_response();
                let status = response.status();
                (status, json_body(response).await)
            };
            assert_eq!(status, status_code, "{body}: {json}");
            let error = &json["error"];
            let reason_or_code = error["details"]["reason"]
                .as_str()
                .or(error["code"].as_str());
            assert_eq!(reason_or_code, Some(reason), "{json}");
            assert_eq!(error["details"]["step"], "freeze", "{json}");
            assert!(
                error["message"].as_str().unwrap().contains(needle),
                "{json}"
            );
            assert!(mailer.sent.borrow().is_empty(), "{body}");
            assert!(publisher.objects.borrow().is_empty(), "{body}");
            assert_eq!(
                crate::documents::store::get_document(&conn, 1)
                    .unwrap()
                    .status,
                crate::documents::model::DocumentStatus::Draft
            );
        }
    }

    async fn post_ok(
        app: &axum::Router,
        token: &str,
        uri: &str,
        body: serde_json::Value,
    ) -> serde_json::Value {
        let (status, json) = post_json(app, uri, token, &body).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {json}");
        json
    }

    #[tokio::test]
    async fn accept_then_countersign_reaches_executed_and_the_flags_follow() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let id = sent_document(&db_path);
        let (app, token) = app_for(&db_path);

        let before = ok_json(&app, &format!("/api/documents/{id}"), &token).await;
        assert_eq!(before["canCountersign"], false, "{before}");
        assert_eq!(before["canAccept"], true, "{before}");

        let accepted = post_ok(
            &app,
            &token,
            &format!("/api/documents/{id}/accept"),
            serde_json::json!({ "name": "Pat Example", "date": "2026-10-06" }),
        )
        .await;
        assert_eq!(accepted["status"], "accepted", "{accepted}");
        let queued: i64 = crate::db::get_connection(&db_path)
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM operator_notices WHERE kind = 'document_accepted'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(queued, 1, "one notice for the acceptance");
        assert_eq!(accepted["canCountersign"], true, "{accepted}");
        assert_eq!(accepted["canAccept"], false, "{accepted}");
        assert!(accepted["warnings"].is_array(), "{accepted}");
        let signature = &accepted["versions"][0]["signatures"][0];
        assert_eq!(signature["method"], "manual", "{accepted}");
        assert_eq!(signature["signedAt"], "2026-10-06", "{accepted}");

        let executed = post_ok(
            &app,
            &token,
            &format!("/api/documents/{id}/countersign"),
            serde_json::json!({ "name": "Sam Example" }),
        )
        .await;
        assert_eq!(executed["status"], "executed", "{executed}");
        assert_eq!(executed["canCountersign"], false, "{executed}");
        assert_eq!(executed["canWithdraw"], false, "{executed}");
        let warnings: Vec<&str> = executed["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w.as_str().unwrap())
            .collect();
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("Mailgun is not configured")),
            "{executed}"
        );
    }

    #[cfg(feature = "pdf")]
    #[tokio::test]
    async fn the_operator_download_is_the_full_record_with_the_signers_network_details() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = crate::db::open_connection(&db_path, None).unwrap();
        let (id, _, _) = sent_document_with_fakes(&conn, db_path.parent().unwrap());
        crate::documents::testing::accept_online(&conn, id, "Pat Example", "Mozilla/5.0 (X11)");
        crate::documents::record::record_countersign(&conn, id, "Sam Example", None, "2026-10-07")
            .unwrap();
        drop(conn);
        let (app, token) = app_for(&db_path);

        let response = get_response(
            &app,
            &format!("/api/documents/{id}/signing-record.pdf"),
            &token,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let text = crate::pdf::extract_text(&body_bytes(response).await);
        assert!(
            text.contains("203.0.113.7") && text.contains("Mozilla/5.0 (X11)"),
            "{text}"
        );
        assert!(!text.contains("This copy leaves out"), "{text}");
    }

    #[cfg(feature = "pdf")]
    #[tokio::test]
    async fn an_executed_document_serves_the_signing_record_kept_at_countersign() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let id = sent_document(&db_path);
        let (app, token) = app_for(&db_path);
        let uri = format!("/api/documents/{id}/signing-record.pdf");

        let (status, body) = get_json(&app, &uri, &token).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "document_not_executed");
        let (status, body) = post_json(
            &app,
            &format!("/api/documents/{id}/signing-record"),
            &token,
            &serde_json::json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "document_not_executed");
        let before = ok_json(&app, &format!("/api/documents/{id}"), &token).await;
        assert_eq!(before["canRepublishSigningRecord"], false, "{before}");

        for (step, name) in [("accept", "Pat Example"), ("countersign", "Sam Example")] {
            post_ok(
                &app,
                &token,
                &format!("/api/documents/{id}/{step}"),
                serde_json::json!({ "name": name, "date": "2026-10-07" }),
            )
            .await;
        }
        let kept = std::fs::read(
            db_path
                .parent()
                .unwrap()
                .join(crate::documents::signing_record::signing_record_rel(id, 1)),
        )
        .expect("the countersign kept a local copy");

        let response = get_response(&app, &uri, &token).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(content_type(&response), "application/pdf");
        assert_eq!(
            header_str(&response, header::CONTENT_DISPOSITION),
            "inline; filename=\"Website-rebuild-v1-signing-record.pdf\""
        );
        assert_eq!(body_bytes(response).await, kept);

        let copy = get_response(&app, &format!("/api/documents/{id}/executed.pdf"), &token).await;
        assert_eq!(copy.status(), StatusCode::OK);
        assert_eq!(
            header_str(&copy, header::CONTENT_DISPOSITION),
            "inline; filename=\"Website-rebuild-v1-executed.pdf\""
        );
        let kept_copy = std::fs::read(
            db_path
                .parent()
                .unwrap()
                .join(crate::documents::signing_record::executed_copy_rel(id, 1)),
        )
        .expect("the countersign kept an executed copy");
        assert_eq!(body_bytes(copy).await, kept_copy);
        let detail = ok_json(&app, &format!("/api/documents/{id}"), &token).await;
        assert_eq!(
            detail["versions"][0]["executedChecksum"],
            crate::documents::model::checksum_of(&kept_copy),
            "{detail}"
        );

        let (status, _) = get_json(&app, "/api/documents/999/signing-record.pdf", &token).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let republished = post_ok(
            &app,
            &token,
            &format!("/api/documents/{id}/signing-record"),
            serde_json::json!({}),
        )
        .await;
        assert_eq!(republished["status"], "executed", "{republished}");
        assert_eq!(
            republished["canRepublishSigningRecord"], true,
            "{republished}"
        );
        assert_eq!(republished["published"], false, "{republished}");
        assert!(
            republished["warnings"].as_array().unwrap().iter().any(|w| w
                .as_str()
                .unwrap()
                .starts_with(
                    "Warning: R2 is not configured, so the signing record was not published"
                )),
            "{republished}"
        );
        let (status, _) = post_json(
            &app,
            "/api/documents/999/signing-record",
            &token,
            &serde_json::json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn decline_from_accepted_is_a_409_document_accepted() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let id = sent_document(&db_path);
        let (app, token) = app_for(&db_path);
        post_ok(
            &app,
            &token,
            &format!("/api/documents/{id}/accept"),
            serde_json::json!({ "name": "Pat Example" }),
        )
        .await;

        let (status, body) = post_json(
            &app,
            &format!("/api/documents/{id}/decline"),
            &token,
            &serde_json::json!({ "note": "Changed our minds" }),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "document_accepted");
        let detail = ok_json(&app, &format!("/api/documents/{id}"), &token).await;
        assert_eq!(detail["status"], "accepted", "{detail}");
    }

    #[tokio::test]
    async fn decline_records_the_note_and_the_status() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let id = sent_document(&db_path);
        let (app, token) = app_for(&db_path);
        let declined = post_ok(
            &app,
            &token,
            &format!("/api/documents/{id}/decline"),
            serde_json::json!({ "note": "Budget moved" }),
        )
        .await;
        assert_eq!(declined["status"], "declined", "{declined}");
        assert_eq!(declined["declineNote"], "Budget moved", "{declined}");
    }

    #[tokio::test]
    async fn request_changes_with_an_empty_note_is_a_400() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let id = sent_document(&db_path);
        let (app, token) = app_for(&db_path);
        let uri = format!("/api/documents/{id}/request-changes");

        let (status, body) = post_json(
            &app,
            &uri,
            &token,
            &serde_json::json!({ "name": "Pat Example", "note": "  " }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

        let changed = post_ok(
            &app,
            &token,
            &uri,
            serde_json::json!({ "name": "Pat Example", "note": "Fix the dates" }),
        )
        .await;
        assert_eq!(changed["status"], "changes_requested", "{changed}");
    }

    #[tokio::test]
    async fn a_bad_date_or_unknown_field_is_a_400_and_records_nothing() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let id = sent_document(&db_path);
        let (app, token) = app_for(&db_path);
        let uri = format!("/api/documents/{id}/accept");

        for body in [
            serde_json::json!({ "name": "Pat Example", "date": "March" }),
            serde_json::json!({ "name": "Pat Example", "status": "executed" }),
        ] {
            let (status, json) = post_json(&app, &uri, &token, &body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {json}");
        }
        let detail = ok_json(&app, &format!("/api/documents/{id}"), &token).await;
        assert_eq!(detail["status"], "sent", "{detail}");
    }

    #[tokio::test]
    async fn withdraw_answers_its_teardown_warnings_as_data() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let id = sent_document(&db_path);
        let (app, token) = app_for(&db_path);
        let uri = format!("/api/documents/{id}/withdraw");

        let (status, body) = post_json(&app, &uri, &token, &serde_json::json!({ "x": 1 })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

        let (status, body) = post_json(&app, &uri, &token, &serde_json::json!({})).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert!(
            body["error"]["message"]
                .as_str()
                .unwrap()
                .contains("\"skipResponseCheck\": true"),
            "no response store is configured, so the responses are unchecked: {body}"
        );

        let withdrawn = post_ok(
            &app,
            &token,
            &uri,
            serde_json::json!({ "skipResponseCheck": true }),
        )
        .await;
        assert_eq!(withdrawn["status"], "withdrawn", "{withdrawn}");
        assert_eq!(withdrawn["canWithdraw"], false, "{withdrawn}");
        assert!(
            !withdrawn["warnings"]
                .as_array()
                .expect("warnings")
                .is_empty(),
            "no publisher is configured, so the teardown warns: {withdrawn}"
        );

        let (status, body) = post_json(&app, &uri, &token, &serde_json::json!({})).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "document_terminal");
    }

    #[tokio::test]
    async fn withdraw_names_its_recipients_first_and_reports_who_was_not_emailed() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let id = sent_document(&db_path);
        let (app, token) = app_for(&db_path);

        let (status, listed) = get_json(
            &app,
            &format!("/api/documents/{id}/withdraw-recipients"),
            &token,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{listed}");
        let recipients = listed["recipients"].as_array().expect("recipients");
        assert!(!recipients.is_empty(), "{listed}");
        assert_eq!(recipients[0]["role"], "signer", "{listed}");

        let withdrawn = post_ok(
            &app,
            &token,
            &format!("/api/documents/{id}/withdraw"),
            serde_json::json!({
                "note": "A corrected version will follow.",
                "skipResponseCheck": true
            }),
        )
        .await;
        assert_eq!(withdrawn["status"], "withdrawn", "{withdrawn}");
        let emails = &withdrawn["emails"];
        assert_eq!(emails["emailed"], serde_json::json!([]), "{withdrawn}");
        let missed = emails["notEmailed"].as_array().expect("notEmailed");
        assert_eq!(
            missed.len(),
            recipients.len(),
            "no mailer is configured: {withdrawn}"
        );
        assert_eq!(missed[0]["email"], recipients[0]["email"]);
        assert!(
            missed[0]["reason"].as_str().unwrap().contains("Mailgun"),
            "{withdrawn}"
        );
    }

    #[tokio::test]
    async fn withdraw_asked_not_to_email_says_it_skipped_and_a_draft_lists_nobody() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let id = sent_document(&db_path);
        let (app, token) = app_for(&db_path);
        let withdrawn = post_ok(
            &app,
            &token,
            &format!("/api/documents/{id}/withdraw"),
            serde_json::json!({ "email": false, "skipResponseCheck": true }),
        )
        .await;
        assert_eq!(withdrawn["emails"]["skipped"], true, "{withdrawn}");
        assert_eq!(withdrawn["emails"]["notEmailed"], serde_json::json!([]));

        let (status, body) =
            get_json(&app, "/api/documents/9999/withdraw-recipients", &token).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    }

    use super::ActionResult;
    use crate::server::error::ApiResult;
    use crate::server::routes::CancelRequest;

    /// A document sent to `pat()` and `sam()`, opened with a message, and the
    /// fakes to withdraw it with.
    fn sent_with_message() -> (
        tempfile::TempDir,
        rusqlite::Connection,
        i64,
        crate::documents::testing::FakeDocumentPublisher,
    ) {
        let (dir, conn) = crate::documents::testing::test_conn();
        let (id, publisher, _) =
            crate::documents::testing::sent_document_with_fakes(&conn, dir.path());
        let version = super::latest_version(&conn, id).unwrap();
        conn.execute(
            "UPDATE document_versions SET email_greeting = 'Hi ${firstName}, please sign by Friday.' WHERE id = ?1",
            [version.id],
        )
        .unwrap();
        (dir, conn, id, publisher)
    }

    fn withdraw_sent(
        request: &CancelRequest,
    ) -> (
        ApiResult<ActionResult>,
        crate::documents::testing::FakeMailer,
    ) {
        let (dir, conn, id, publisher) = sent_with_message();
        let mailer = crate::documents::testing::FakeMailer::default();
        let result = super::withdraw_with(
            &conn,
            dir.path(),
            id,
            "2026-10-12",
            "Initech",
            request,
            Some(&publisher),
            Some(&crate::documents::testing::FakeResponseSource::default()),
            Ok(&mailer),
        );
        (result, mailer)
    }

    #[test]
    fn a_withdrawal_opens_plainly_and_carries_the_note() {
        let (result, mailer) = withdraw_sent(&CancelRequest {
            note: Some("A corrected version will follow.".into()),
            ..CancelRequest::default()
        });
        let result = result.expect("withdraws");
        assert_eq!(result.emails.as_ref().unwrap().emailed.len(), 2);
        for mail in mailer.sent.borrow().iter() {
            assert!(mail.text.starts_with("Hello "), "{}", mail.text);
            assert!(!mail.text.contains("sign by Friday"), "{}", mail.text);
            assert!(
                mail.text.contains("\n\nA corrected version will follow.\n"),
                "{}",
                mail.text
            );
        }
    }

    #[test]
    fn a_withdrawal_message_replaces_the_opening() {
        let (result, mailer) = withdraw_sent(&CancelRequest {
            message: Some("Dear ${fullName},".into()),
            ..CancelRequest::default()
        });
        result.expect("withdraws");
        let sent = mailer.sent.borrow();
        assert!(
            sent[0].text.starts_with("Dear Pat Example,"),
            "{}",
            sent[0].text
        );
    }

    #[test]
    fn a_withdrawal_asked_not_to_email_sends_nothing() {
        let (result, mailer) = withdraw_sent(&CancelRequest {
            email: Some(false),
            ..CancelRequest::default()
        });
        assert!(result.expect("withdraws").emails.unwrap().skipped);
        assert!(mailer.sent.borrow().is_empty());
    }

    #[test]
    fn an_api_withdrawal_names_a_response_it_could_not_record() {
        use crate::documents::wire::ResponseAction;
        let (dir, conn, id, publisher) = sent_with_message();
        let source = crate::documents::testing::FakeResponseSource::default();
        let respond = |index, action, at| {
            crate::documents::testing::respond_online(&conn, &source, id, index, action, at)
        };
        respond(1, ResponseAction::RequestChanges, "2026-10-06T10:00:00Z");
        respond(0, ResponseAction::Accept, "2026-10-06T10:05:00Z");
        let mailer = crate::documents::testing::FakeMailer::default();
        let Err(refused) = super::withdraw_with(
            &conn,
            dir.path(),
            id,
            "2026-10-12",
            "Initech",
            &CancelRequest::default(),
            Some(&publisher),
            Some(&source),
            Ok(&mailer),
        ) else {
            panic!("refused without skipResponseCheck")
        };
        let said = format!("{refused:?}");
        assert!(said.contains("document_responses_unchecked"), "{said}");
        assert!(
            said.contains(
                "\"unrecorded\": Array [String(\"Pat Example's response was not recorded"
            ),
            "{said}"
        );
        assert!(mailer.sent.borrow().is_empty());
    }

    #[test]
    fn an_api_withdrawal_says_what_its_check_recorded() {
        let (dir, conn, id, publisher) = sent_with_message();
        let source = crate::documents::testing::FakeResponseSource::default();
        crate::documents::testing::respond_online(
            &conn,
            &source,
            id,
            0,
            crate::documents::wire::ResponseAction::RequestChanges,
            "2026-10-06T10:00:00Z",
        );
        let mailer = crate::documents::testing::FakeMailer::default();
        let result = super::withdraw_with(
            &conn,
            dir.path(),
            id,
            "2026-10-12",
            "Initech",
            &CancelRequest::default(),
            Some(&publisher),
            Some(&source),
            Ok(&mailer),
        )
        .expect("a change request does not stop a withdrawal");
        assert!(
            result
                .warnings
                .iter()
                .any(|w| w.starts_with("Recorded while checking the responses: Pat Example")),
            "{:?}",
            result.warnings
        );
    }

    #[test]
    fn an_api_withdrawal_past_unchecked_responses_says_so_in_the_email() {
        let (dir, conn, id, publisher) = sent_with_message();
        let down = crate::documents::testing::FakeResponseSource {
            fail_fetch: true,
            ..crate::documents::testing::FakeResponseSource::default()
        };
        let mailer = crate::documents::testing::FakeMailer::default();
        let Err(refused) = super::withdraw_with(
            &conn,
            dir.path(),
            id,
            "2026-10-12",
            "Initech",
            &CancelRequest::default(),
            Some(&publisher),
            Some(&down),
            Ok(&mailer),
        ) else {
            panic!("refused without skipResponseCheck")
        };
        assert!(
            format!("{refused:?}").contains("document_responses_unchecked"),
            "{refused:?}"
        );
        super::withdraw_with(
            &conn,
            dir.path(),
            id,
            "2026-10-12",
            "Initech",
            &CancelRequest {
                skip_response_check: true,
                ..CancelRequest::default()
            },
            Some(&publisher),
            Some(&down),
            Ok(&mailer),
        )
        .expect("withdraws");
        assert!(mailer.sent.borrow()[0]
            .text
            .contains(crate::invoicing::client_emails::RESPONSES_UNCHECKED_LINE));
    }

    #[test]
    fn a_withdrawal_whose_list_changed_since_it_was_shown_is_refused() {
        let (result, mailer) = withdraw_sent(&CancelRequest {
            expected: Some(vec!["pat@cedar.test".into()]),
            ..CancelRequest::default()
        });
        let Err(err) = result else { panic!("refused") };
        let err = format!("{err:?}");
        assert!(err.contains("cancel_recipients_changed"), "{err}");
        assert!(mailer.sent.borrow().is_empty());
    }

    #[tokio::test]
    async fn a_manual_verb_on_an_unknown_document_is_a_404() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);
        let (status, body) = post_json(
            &app,
            "/api/documents/9999/accept",
            &token,
            &serde_json::json!({ "name": "Pat Example" }),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "document_not_found");
    }

    #[tokio::test]
    async fn sync_with_nothing_configured_is_a_409_naming_the_keys() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, json) =
            post_json(&app, "/api/documents/sync", &token, &serde_json::json!({})).await;
        assert_eq!(status, StatusCode::CONFLICT, "{json}");
        let details = &json["error"]["details"];
        assert_eq!(details["reason"], "sync_not_configured", "{json}");
        assert_eq!(
            details["missing"],
            serde_json::json!([
                "r2_account_id",
                "r2_access_key",
                "r2_secret_key",
                "r2_private_bucket"
            ]),
            "{json}"
        );
    }

    fn sent_with_online_accept(
        conn: &rusqlite::Connection,
        dir: &std::path::Path,
    ) -> (i64, FakeDocumentPublisher, FakeResponseSource) {
        use crate::documents::store::{get_document, latest_version, recipients};
        let (id, publisher, source) = sent_document_with_fakes(conn, dir);
        let doc = get_document(conn, id).unwrap();
        let version = latest_version(conn, id).unwrap();
        let signer = recipients(conn, version.id).unwrap().remove(0);
        source.put_response(
            &doc.token,
            1,
            &signer.token,
            crate::documents::wire::DocumentResponse {
                action: crate::documents::wire::ResponseAction::Accept,
                version: 1,
                checksum: version.checksum.clone(),
                recipient_token: signer.token.clone(),
                typed_name: Some("Pat Example".into()),
                title: None,
                consent: Some(true),
                note: None,
                received_at: "2026-10-05T17:04:11Z".into(),
                ip: None,
                user_agent: None,
            },
        );
        (id, publisher, source)
    }

    #[test]
    fn sync_with_records_an_online_accept() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = crate::db::open_connection(&db_path, None).unwrap();
        let (id, publisher, source) = sent_with_online_accept(&conn, db_path.parent().unwrap());

        let report = super::sync_with(&conn, "Initech", &source, Some(&publisher)).expect("syncs");
        assert_eq!((report.documents_checked, report.recorded), (1, 1));
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["lines"][0]["documentId"], id, "{json}");
        assert_eq!(json["lines"][0]["status"], "accepted", "{json}");
        assert_eq!(json["failures"], serde_json::json!([]), "{json}");
    }

    #[tokio::test]
    async fn a_sync_where_every_document_failed_on_the_database_is_a_500() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = crate::db::open_connection(&db_path, None).unwrap();
        let (_, publisher, source) = sent_with_online_accept(&conn, db_path.parent().unwrap());
        conn.execute_batch("ALTER TABLE document_recipients RENAME TO gone")
            .unwrap();

        let err = super::sync_with(&conn, "Initech", &source, Some(&publisher))
            .expect_err("the only document fails");
        let (status, json) = {
            use axum::response::IntoResponse;
            let response = err.into_response();
            let status = response.status();
            (status, json_body(response).await)
        };
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{json}");
        assert_eq!(json["error"]["code"], "internal", "{json}");
        assert!(json["error"]["details"].get("service").is_none(), "{json}");
    }

    #[tokio::test]
    async fn a_sync_where_every_document_failed_is_a_502_naming_r2() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = crate::db::open_connection(&db_path, None).unwrap();
        let (_, publisher, mut source) = sent_with_online_accept(&conn, db_path.parent().unwrap());
        source.fail_fetch = true;

        let err = super::sync_with(&conn, "Initech", &source, Some(&publisher))
            .expect_err("the only document fails");
        let (status, json) = {
            use axum::response::IntoResponse;
            let response = err.into_response();
            let status = response.status();
            (status, json_body(response).await)
        };
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{json}");
        assert_eq!(json["error"]["code"], "upstream_failed", "{json}");
        assert_eq!(json["error"]["details"]["service"], "r2", "{json}");
    }

    #[tokio::test]
    async fn accept_and_countersign_store_a_title_and_refuse_an_over_long_one() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let id = sent_document(&db_path);
        let (app, token) = app_for(&db_path);

        let accepted = post_ok(
            &app,
            &token,
            &format!("/api/documents/{id}/accept"),
            serde_json::json!({ "name": "Pat Example", "title": "Director of Operations", "date": "2026-10-06" }),
        )
        .await;
        assert_eq!(
            accepted["versions"][0]["signatures"][0]["title"], "Director of Operations",
            "{accepted}"
        );

        let long = "x".repeat(crate::documents::model::SIGNER_TEXT_MAX_CHARS + 1);
        let (status, body) = post_json(
            &app,
            &format!("/api/documents/{id}/countersign"),
            &token,
            &serde_json::json!({ "name": "Sam Example", "title": long, "date": "2026-10-07" }),
        )
        .await;
        assert!(status.is_client_error(), "{status}: {body}");

        let executed = post_ok(
            &app,
            &token,
            &format!("/api/documents/{id}/countersign"),
            serde_json::json!({ "name": "Sam Example", "title": "Managing Partner", "date": "2026-10-07" }),
        )
        .await;
        let titles: Vec<_> = executed["versions"][0]["signatures"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["title"].clone())
            .collect();
        assert_eq!(
            titles,
            [
                serde_json::json!("Director of Operations"),
                serde_json::json!("Managing Partner")
            ],
            "{executed}"
        );
    }

    #[cfg(feature = "pdf")]
    #[tokio::test]
    async fn the_executed_copy_download_merges_the_kept_record_without_writing_anything() {
        use crate::documents::signing_record::{executed_copy_rel, signing_record_rel};
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let data_dir = db_path.parent().unwrap().to_path_buf();
        let id = sent_document(&db_path);
        let (app, token) = app_for(&db_path);
        let uri = format!("/api/documents/{id}/executed.pdf");

        let (status, body) = get_json(&app, &uri, &token).await;
        assert!(
            status.is_client_error(),
            "not yet executed: {status} {body}"
        );
        let (status, _) = get_json(&app, "/api/documents/999/executed.pdf", &token).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        for (step, name) in [("accept", "Pat Example"), ("countersign", "Sam Example")] {
            post_ok(
                &app,
                &token,
                &format!("/api/documents/{id}/{step}"),
                serde_json::json!({ "name": name, "date": "2026-10-07" }),
            )
            .await;
        }
        std::fs::remove_file(data_dir.join(executed_copy_rel(id, 1))).unwrap();
        let record_path = data_dir.join(signing_record_rel(id, 1));
        let kept_record = std::fs::read(&record_path).unwrap();
        let conn = crate::db::open_connection(&db_path, None).unwrap();
        let version = crate::documents::store::latest_version(&conn, id).unwrap();
        let signed = std::fs::read(data_dir.join(&version.file_path)).unwrap();

        let response = get_response(&app, &uri, &token).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            header_str(&response, header::CONTENT_DISPOSITION),
            "inline; filename=\"Website-rebuild-v1-executed.pdf\""
        );
        assert_eq!(
            body_bytes(response).await,
            crate::pdf::append_pdf(&signed, &kept_record).unwrap()
        );
        assert_eq!(std::fs::read(&record_path).unwrap(), kept_record);
        assert!(!data_dir.join(executed_copy_rel(id, 1)).exists());
        let after = crate::documents::store::latest_version(&conn, id).unwrap();
        assert_eq!(
            (&after.executed_checksum, &after.executed_public_checksum),
            (
                &version.executed_checksum,
                &version.executed_public_checksum
            )
        );

        std::fs::write(
            data_dir.join(&version.file_path),
            b"%PDF-1.4\nnot a pdf\n%%EOF\n",
        )
        .unwrap();
        let (status, body) = get_json(&app, &uri, &token).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(
            body["error"]["details"]["reason"], "executed_copy_unavailable",
            "{body}"
        );
        assert_eq!(std::fs::read(&record_path).unwrap(), kept_record);
    }

    // -----------------------------------------------------------------------
    // Email greeting and preview
    // -----------------------------------------------------------------------

    fn set_document_greeting(db_path: &std::path::Path, text: &str) {
        crate::db::set_metadata(
            &crate::db::open_connection(db_path, None).unwrap(),
            crate::invoicing::greeting::DOCUMENT_GREETING_KEY,
            text,
        )
        .unwrap();
    }

    fn preview_body(greeting: Option<&str>) -> serde_json::Value {
        let mut body = serde_json::json!({
            "signer": { "name": "Pat Example", "email": "pat@cedar.test" },
            "collaborators": [{ "name": "Sam Example", "email": "sam@cedar.test" }],
        });
        if let Some(greeting) = greeting {
            body["greeting"] = serde_json::json!(greeting);
        }
        body
    }

    #[tokio::test]
    async fn the_email_preview_has_one_email_per_recipient_with_the_greeting() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        set_document_greeting(&db_path, "Thanks for the call, Cedar Systems.");
        let (app, token) = app_for(&db_path);
        let uri = "/api/documents/1/email-preview";

        let (status, body) = post_json(&app, uri, &token, &preview_body(None)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let emails = body["emails"].as_array().expect("emails");
        assert_eq!(emails.len(), 2, "{body}");
        assert_eq!(emails[0]["role"], "signer");
        assert_eq!(emails[0]["to"], "Pat Example <pat@cedar.test>");
        assert_eq!(emails[1]["role"], "collaborator");
        assert_eq!(emails[1]["to"], "Sam Example <sam@cedar.test>");
        assert!(emails[0]["subject"]
            .as_str()
            .unwrap()
            .starts_with("Please review and sign: Website rebuild"));
        assert_eq!(
            emails[0]["attachments"],
            serde_json::json!(["Website-rebuild-v1.pdf"])
        );
        for email in emails {
            let text = email["body"].as_str().unwrap();
            assert!(
                text.starts_with("Thanks for the call, Cedar Systems.\n\n"),
                "{text}"
            );
            assert!(text.contains("[link created when sent]"), "{text}");
        }
        assert!(emails[0]["body"]
            .as_str()
            .unwrap()
            .starts_with("Thanks for the call, Cedar Systems.\n\nPlease review"));
        assert_eq!(
            body["linkPlaceholders"],
            serde_json::json!(["[link created when sent]"])
        );

        let (_, body) = post_json(
            &app,
            uri,
            &token,
            &preview_body(Some("  Over to you, Juniper Labs.  ")),
        )
        .await;
        assert!(
            body["emails"][0]["body"]
                .as_str()
                .unwrap()
                .starts_with("Over to you, Juniper Labs.\n\nPlease review"),
            "{body}"
        );

        let (_, body) = post_json(&app, uri, &token, &preview_body(Some(""))).await;
        assert!(
            body["emails"][0]["body"]
                .as_str()
                .unwrap()
                .starts_with("Hello Pat Example,\n\nPlease review"),
            "{body}"
        );

        // Nothing was frozen, published or recorded.
        let detail = ok_json(&app, "/api/documents/1", &token).await;
        assert_eq!(detail["status"], "draft", "{detail}");
        assert_eq!(detail["versions"][0]["recipients"], serde_json::json!([]));
        assert_eq!(detail["versions"][0]["sentAt"], serde_json::Value::Null);
        assert_eq!(
            detail["versions"][0]["emailGreeting"],
            serde_json::Value::Null
        );
    }

    #[tokio::test]
    async fn the_email_preview_refuses_what_the_send_would_refuse() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);
        let uri = "/api/documents/1/email-preview";

        // The billing contact has no name, so the default signer is refused.
        let (status, body) = post_json(&app, uri, &token, &serde_json::json!({})).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "signer_name_required");

        let (status, body) = post_json(
            &app,
            uri,
            &token,
            &serde_json::json!({
                "signer": { "name": "Pat Example", "email": "pat@cedar.test" },
                "collaborators": [{ "name": "Pat Again", "email": "PAT@cedar.test" }],
            }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

        let (status, body) =
            post_json(&app, uri, &token, &serde_json::json!({ "confirm": true })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "unknown field: {body}");

        let long = "a".repeat(crate::invoicing::greeting::EMAIL_GREETING_MAX_CHARS + 1);
        let (status, body) = post_json(&app, uri, &token, &preview_body(Some(&long))).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["error"]["code"], "greeting_invalid");

        let (status, body) = post_json(
            &app,
            "/api/documents/999/email-preview",
            &token,
            &preview_body(None),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "document_not_found");

        let id = sent_document(&db_path);
        let (status, body) = post_json(
            &app,
            &format!("/api/documents/{id}/email-preview"),
            &token,
            &preview_body(None),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "a sent document: {body}");
    }

    #[test]
    fn a_send_carries_the_default_an_override_or_no_greeting_and_records_it() {
        let _config = TempConfig::new();
        let cases: [(Option<&str>, Option<&str>); 3] = [
            (None, Some("Thanks for the call, Cedar Systems.")),
            (
                Some("  Over to you, Juniper Labs.  "),
                Some("Over to you, Juniper Labs."),
            ),
            (Some(""), None),
        ];
        for (requested, expected) in cases {
            let (_dir, db_path) = seeded_db();
            set_document_greeting(&db_path, "Thanks for the call, Cedar Systems.");
            let conn = crate::db::open_connection(&db_path, None).unwrap();
            let mailer = FakeMailer::default();
            let mut request = send_request(&[("Sam Example", "sam@acme.test")]);
            request.greeting = requested.map(str::to_string);

            let result = super::send_with(
                &conn,
                db_path.parent().unwrap(),
                1,
                request,
                "Initech",
                None,
                "2026-10-05",
                &FakeDocumentPublisher::default(),
                &mailer,
                &FakeResponseSource::default(),
            )
            .expect("sends");

            let json = serde_json::to_value(&result).expect("serializes");
            let version = &json["document"]["versions"][0];
            assert_eq!(
                version["emailGreeting"],
                serde_json::json!(expected),
                "{requested:?}: {json}"
            );
            for mail in mailer.sent.borrow().iter() {
                let ask = match expected {
                    Some(text) => mail.text.strip_prefix(&format!("{text}\n\n")),
                    None => mail
                        .text
                        .strip_prefix("Hello ")
                        .and_then(|rest| rest.split_once(",\n\n"))
                        .map(|(_, ask)| ask),
                }
                .unwrap_or_else(|| panic!("{requested:?}: {}", mail.text));
                assert!(
                    ask.starts_with("Please review") || ask.starts_with("The attached"),
                    "{requested:?}: {}",
                    mail.text
                );
            }
            assert_eq!(mailer.sent.borrow().len(), 2);
        }
    }

    #[test]
    fn a_greeting_over_the_limit_refuses_the_send_before_anything_is_published() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = crate::db::open_connection(&db_path, None).unwrap();
        let publisher = FakeDocumentPublisher::default();
        let mailer = FakeMailer::default();
        let mut request = send_request(&[]);
        request.greeting =
            Some("a".repeat(crate::invoicing::greeting::EMAIL_GREETING_MAX_CHARS + 1));

        let err = super::send_with(
            &conn,
            db_path.parent().unwrap(),
            1,
            request,
            "Initech",
            None,
            "2026-10-05",
            &publisher,
            &mailer,
            &FakeResponseSource::default(),
        )
        .expect_err("too long");
        assert_eq!(
            err.code(),
            crate::server::error::ApiErrorCode::GreetingInvalid
        );
        assert!(publisher.objects.borrow().is_empty());
        assert!(mailer.sent.borrow().is_empty());
    }

    #[tokio::test]
    async fn an_unknown_placeholder_refuses_the_send_before_anything_is_published() {
        use axum::response::IntoResponse;

        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let conn = crate::db::open_connection(&db_path, None).unwrap();
        let publisher = FakeDocumentPublisher::default();
        let mailer = FakeMailer::default();
        let mut request = send_request(&[]);
        request.greeting = Some("Re ${invoiceNumber}".into());

        let err = super::send_with(
            &conn,
            db_path.parent().unwrap(),
            1,
            request,
            "Initech",
            None,
            "2026-10-05",
            &publisher,
            &mailer,
            &FakeResponseSource::default(),
        )
        .expect_err("unknown placeholder");
        let response = err.into_response();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let json = json_body(response).await;
        assert_eq!(json["error"]["code"], "greeting_invalid", "{json}");
        assert_eq!(json["error"]["details"]["placeholder"], "invoiceNumber");
        assert_eq!(json["error"]["details"]["step"], "load", "{json}");
        assert!(json["error"]["details"].get("maxChars").is_none(), "{json}");
        assert!(publisher.objects.borrow().is_empty());
        assert!(mailer.sent.borrow().is_empty());
    }

    #[tokio::test]
    async fn the_email_preview_refuses_an_invoice_placeholder() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let (status, body) = post_json(
            &app,
            "/api/documents/1/email-preview",
            &token,
            &preview_body(Some("Re ${invoiceNumber}")),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["error"]["code"], "greeting_invalid");
        assert_eq!(body["error"]["details"]["placeholder"], "invoiceNumber");
        assert!(body["error"]["details"].get("maxChars").is_none(), "{body}");
    }
}
