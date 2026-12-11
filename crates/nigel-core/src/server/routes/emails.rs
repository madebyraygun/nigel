//! Settings → Emails: the subject and body of every email Nigel sends a
//! client, as templates. Parity target is `nigel email`.
//!
//! A preview and a test fill the draft in the request from a sample record and
//! write nothing. A test goes to the signed-in operator alone — a shared-mode
//! user's own address, or `notify_email` for the local owner — and the
//! request has no field that could name anyone else.

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use crate::invoicing::client_emails::{sample, send_test};
use crate::invoicing::email_templates::{
    self, check_template, EmailKind, EmailTemplateView, Part, SavedTemplate,
};
use crate::invoicing::greeting::{refusal_in_context, EmailPreview, PreviewEmail};

use super::super::error::{ApiError, ApiResult};
use super::super::extract::{ApiJson, ApiPath};
use super::super::principal::Principal;
use super::super::state::AppState;
use super::with_conn;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/settings/emails", get(list))
        .route(
            "/settings/emails/{key}",
            axum::routing::put(put).delete(reset),
        )
        .route("/settings/emails/{key}/preview", post(preview))
        .route("/settings/emails/{key}/test", post(test))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct EmailList {
    emails: Vec<EmailTemplateView>,
}

/// A draft: the subject and body as the editor holds them.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Draft {
    subject: String,
    body: String,
}

fn kind_of(key: &str) -> ApiResult<EmailKind> {
    EmailKind::from_key(key).ok_or_else(|| {
        let known: Vec<&str> = EmailKind::ALL.iter().map(|k| k.key()).collect();
        ApiError::not_found(format!(
            "There is no email called {key:?}. The emails are: {}.",
            known.join(", ")
        ))
    })
}

/// The draft checked, each refusal naming its field. A part that matches the
/// built-in wording is the built-in wording, so a preview of the default is
/// exactly the email that goes out.
fn checked(kind: EmailKind, draft: &Draft) -> crate::error::Result<SavedTemplate> {
    let part = |part: Part, text: &str, field: &'static str| {
        check_template(kind, part, text)
            .map(|t| (t != kind.default_text(part)).then_some(t))
            .map_err(|e| refusal_in_context(e, "", Some(field)))
    };
    Ok(SavedTemplate {
        subject: part(Part::Subject, &draft.subject, "subject")?,
        body: part(Part::Body, &draft.body, "body")?,
    })
}

/// `GET /api/settings/emails` — every email, its template, defaults and
/// placeholders.
async fn list(State(state): State<AppState>) -> ApiResult<Json<EmailList>> {
    let emails = with_conn(&state, email_templates::list).await?;
    Ok(Json(EmailList { emails }))
}

/// `PUT /api/settings/emails/{key}` — save a template. A part equal to the
/// built-in wording is not stored.
async fn put(
    State(state): State<AppState>,
    ApiPath(key): ApiPath<String>,
    ApiJson(draft): ApiJson<Draft>,
) -> ApiResult<Json<EmailTemplateView>> {
    let kind = kind_of(&key)?;
    let view = with_conn(&state, move |conn| {
        checked(kind, &draft)?;
        let saved = email_templates::save(conn, kind, &draft.subject, &draft.body)?;
        Ok(EmailTemplateView::of(kind, &saved))
    })
    .await?;
    Ok(Json(view))
}

/// `DELETE /api/settings/emails/{key}` — back to the built-in wording.
async fn reset(
    State(state): State<AppState>,
    ApiPath(key): ApiPath<String>,
) -> ApiResult<Json<EmailTemplateView>> {
    let kind = kind_of(&key)?;
    let view = with_conn(&state, move |conn| {
        email_templates::reset(conn, kind)?;
        Ok(EmailTemplateView::of(kind, &SavedTemplate::default()))
    })
    .await?;
    Ok(Json(view))
}

/// `POST /api/settings/emails/{key}/preview` — the draft filled from a sample
/// record. Writes nothing.
async fn preview(
    State(state): State<AppState>,
    ApiPath(key): ApiPath<String>,
    ApiJson(draft): ApiJson<Draft>,
) -> ApiResult<Json<EmailPreview>> {
    let kind = kind_of(&key)?;
    let preview = with_conn(&state, move |conn| {
        let template = checked(kind, &draft)?;
        sample(conn, kind, &template)
    })
    .await?;
    Ok(Json(preview))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TestSent {
    sent_to: String,
    email: PreviewEmail,
}

/// Where a test goes: a signed-in user's own address, or for the local owner
/// the address operator notices go to. Never a client's.
fn operator_address(principal: &Principal, notify_email: Option<&str>) -> ApiResult<String> {
    let address = match principal {
        Principal::User(user) => Some(user.email.clone()),
        Principal::LocalOwner => notify_email.map(str::to_string),
    };
    address
        .map(|a| a.trim().to_string())
        .filter(|a| !a.is_empty())
        .ok_or_else(|| {
            ApiError::conflict(
                "There is no address of yours to send a test to. Set notify_email, the address Nigel's notices to you go to, and try again.",
                serde_json::json!({ "reason": "no_operator_address" }),
            )
        })
}

/// `POST /api/settings/emails/{key}/test` — the draft, filled from a sample
/// record and marked as a test, emailed to the operator alone.
async fn test(
    State(state): State<AppState>,
    principal: Principal,
    ApiPath(key): ApiPath<String>,
    ApiJson(draft): ApiJson<Draft>,
) -> ApiResult<Json<TestSent>> {
    let kind = kind_of(&key)?;
    let settings = crate::settings::try_load_settings().map_err(ApiError::from)?;
    let notice = crate::settings::notice_config_from(&settings);
    let to = operator_address(&principal, notice.recipient.as_deref())?;
    let config = crate::settings::invoicing_config_from(&settings);
    let company = with_conn(&state, |conn| {
        Ok(crate::invoicing::wiring::company_name(conn))
    })
    .await?;
    let mailer = crate::invoicing::wiring::build_test_mailer(&config, &company).map_err(|e| {
        ApiError::conflict(
            format!("A test cannot be sent until email is set up: {e}"),
            serde_json::json!({ "reason": "mail_not_configured" }),
        )
    })?;
    let sent = with_conn(&state, move |conn| {
        let template = checked(kind, &draft)?;
        send_test(conn, kind, &template, &to, &mailer)
    })
    .await?;
    Ok(Json(TestSent {
        sent_to: sent.to.clone(),
        email: sent,
    }))
}

#[cfg(test)]
#[path = "emails_tests.rs"]
mod tests;
