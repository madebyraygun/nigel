//! Settings → Reminders: the books' switch for payment reminders and their
//! cadence.
//!
//! Parity target is `nigel invoice remind enable|disable` and `nigel invoice
//! remind cadence [set]`. Anyone may read the cadence and what the first run
//! would send; only an admin may change either. Turning reminders on is two
//! requests, as the CLI is two steps: `first-run` says what the first run
//! would send, and `enabled` turns them on once someone has seen it.

use axum::extract::{Query, State};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use chrono::NaiveDate;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::invoicing::cadence::{
    adopted, resolve_cadence_for_display, sample_dates, save_cadence, Cadence, CadenceSource,
    SampleDate,
};
use crate::invoicing::reminders::{
    preview_reminders, reminder_policy_turning_on, reminders_switched_on, switch_reminders_off,
    switch_reminders_on, SendState, FINISHED,
};

use super::super::error::{ApiError, ApiResult};
use super::super::extract::ApiJson;
use super::super::state::AppState;
use super::with_conn;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/settings/reminders", get(get_reminders))
        .route("/settings/reminders/cadence", put(put_cadence))
        .route("/settings/reminders/preview", post(post_preview))
        .route("/settings/reminders/first-run", get(get_first_run))
        .route("/settings/reminders/enabled", put(put_enabled))
}

/// How many repeating steps a sample schedule lists.
const SAMPLE_REPEATS: usize = 3;

/// How far from today the sample invoice is due when no date is given.
const SAMPLE_DUE_IN_DAYS: i64 = 30;

/// The dates a sample invoice would be reminded on.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    /// The sample invoice's due date.
    due: String,
    dates: Vec<SampleDate>,
    /// How the cadence goes on past the last date — `every week until paid` —
    /// or `None` when the dates are all there is.
    then: Option<String>,
}

/// A cadence in words and as dates.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CadencePreview {
    summary: String,
    sample: Sample,
}

/// `GET /api/settings/reminders`: the switch and the cadence these books run
/// under.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReminderSettings {
    enabled: bool,
    cadence: Cadence,
    /// Where `cadence` came from: `books`, `settings` (settings.json's
    /// deprecated `reminder_offsets`) or `default`.
    source: CadenceSource,
    /// What a cadence with nothing saved would be.
    default_cadence: Cadence,
    #[serde(flatten)]
    preview: CadencePreview,
    /// Present when settings.json could not be read, so its deprecated
    /// `reminder_offsets` were not, or when the cadence saved in the books
    /// cannot be read and `cadence` is the one that would apply without it.
    #[serde(skip_serializing_if = "Option::is_none")]
    warning: Option<String>,
    /// On a save that adopted a cadence for these books: the open invoices
    /// it marked finished. Absent otherwise.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    finished: Vec<MarkedFinished>,
}

/// An open invoice marked finished when these books adopted a cadence.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkedFinished {
    number: i64,
    client_name: String,
}

/// Refuses while settings.json cannot be read and these books have yet to
/// adopt a cadence: adoption decides which invoices are finished from
/// `reminder_offsets`, and guessing the default instead could finish the wrong
/// ones.
fn refuse_adopting_blind(
    conn: &Connection,
    settings_warning: &Option<String>,
) -> crate::error::Result<()> {
    match settings_warning {
        Some(warning) if !adopted(conn)? => Err(crate::error::NigelError::Invalid(format!(
            "{warning}. These books have not adopted a cadence yet, and adopting one decides \
             which invoices are finished from those offsets, so fix settings.json first."
        ))),
        _ => Ok(()),
    }
}

/// A cadence as a request carries it. A field this version does not know is
/// refused here, where it is a typo, though a stored cadence tolerates one.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CadenceBody {
    #[serde(default)]
    before: Vec<i64>,
    #[serde(default)]
    after: Vec<i64>,
    #[serde(default)]
    every: Option<i64>,
    #[serde(default)]
    stop_after_days: Option<i64>,
}

impl From<CadenceBody> for Cadence {
    fn from(body: CadenceBody) -> Self {
        Self {
            before: body.before,
            after: body.after,
            every: body.every,
            stop_after_days: body.stop_after_days,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SampleQuery {
    due: Option<String>,
}

/// settings.json's deprecated `reminder_offsets`, and why they could not be
/// read when they could not. A broken settings.json is a warning here, never a
/// failed request: the cadence that matters is the books'.
fn legacy_offsets() -> (Option<Vec<i64>>, Option<String>) {
    match crate::settings::try_load_settings() {
        Ok(settings) => (settings.reminder_offsets, None),
        Err(e) => (
            None,
            Some(format!(
                "settings.json could not be read, so its reminder_offsets were not: {e}"
            )),
        ),
    }
}

/// The sample's due date: `due` as given, or 30 days from today.
fn sample_due(due: Option<&str>) -> ApiResult<NaiveDate> {
    let text = match due {
        Some(due) => super::reports::parse_date("due", due)?,
        None => return Ok(today() + chrono::Duration::days(SAMPLE_DUE_IN_DAYS)),
    };
    NaiveDate::parse_from_str(&text, "%Y-%m-%d")
        .map_err(|_| ApiError::bad_request(format!("due must be YYYY-MM-DD, got {text}")))
}

fn today() -> NaiveDate {
    NaiveDate::parse_from_str(&crate::clock::today(), "%Y-%m-%d").expect("the clock's own format")
}

fn preview_of(cadence: &Cadence, due: NaiveDate) -> CadencePreview {
    let (dates, more) = sample_dates(cadence, due, SAMPLE_REPEATS);
    CadencePreview {
        summary: cadence.summary(),
        sample: Sample {
            due: due.format("%Y-%m-%d").to_string(),
            dates,
            then: more.then(|| cadence.repeat_phrase()).flatten(),
        },
    }
}

fn settings_of(
    conn: &Connection,
    legacy: Option<&[i64]>,
    warning: Option<String>,
    due: NaiveDate,
) -> crate::error::Result<ReminderSettings> {
    let (cadence, source, unreadable) = resolve_cadence_for_display(conn, legacy)?;
    let warning = match (warning, unreadable) {
        (Some(a), Some(b)) => Some(format!("{a} {b}")),
        (a, b) => a.or(b),
    };
    Ok(ReminderSettings {
        enabled: reminders_switched_on(conn)?,
        preview: preview_of(&cadence, due),
        cadence,
        source,
        default_cadence: Cadence::default(),
        warning,
        finished: Vec::new(),
    })
}

async fn get_reminders(
    State(state): State<AppState>,
    Query(query): Query<SampleQuery>,
) -> ApiResult<Json<ReminderSettings>> {
    let due = sample_due(query.due.as_deref())?;
    let (legacy, warning) = legacy_offsets();
    let settings = with_conn(&state, move |conn| {
        settings_of(conn, legacy.as_deref(), warning, due)
    })
    .await?;
    Ok(Json(settings))
}

/// `PUT /api/settings/reminders/cadence`: the whole cadence, validated and
/// stored in the books. A cadence that differs from the one the books last ran
/// under takes effect at the next run: steps that already fell for an open
/// invoice are passed over, never sent late. The first save adopts it, and the
/// answer lists what that marked finished.
async fn put_cadence(
    State(state): State<AppState>,
    ApiJson(cadence): ApiJson<CadenceBody>,
) -> ApiResult<Json<ReminderSettings>> {
    let cadence = Cadence::from(cadence);
    let due = sample_due(None)?;
    let (legacy, warning) = legacy_offsets();
    let today = crate::clock::today();
    let settings = with_conn(&state, move |conn| {
        refuse_adopting_blind(conn, &warning)?;
        let saved = save_cadence(conn, cadence, legacy.as_deref(), &today)?;
        let mut settings = settings_of(conn, legacy.as_deref(), warning, due)?;
        for mark in saved.finished {
            let invoice = crate::invoicing::invoices::get_invoice(conn, mark.invoice)?;
            settings.finished.push(MarkedFinished {
                number: invoice.number,
                client_name: crate::invoicing::clients::get_client(conn, invoice.client_id)?.name,
            });
        }
        Ok(settings)
    })
    .await?;
    Ok(Json(settings))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviewRequest {
    cadence: CadenceBody,
    due: Option<String>,
}

/// `POST /api/settings/reminders/preview`: a cadence being edited, in words
/// and as dates for a sample invoice. Refused as a save would refuse it, and
/// stores nothing.
async fn post_preview(
    ApiJson(request): ApiJson<PreviewRequest>,
) -> ApiResult<Json<CadencePreview>> {
    let cadence = Cadence::from(request.cadence);
    cadence.validate()?;
    let due = sample_due(request.due.as_deref())?;
    Ok(Json(preview_of(&cadence, due)))
}

/// One invoice the first run would remind.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstRunReminder {
    number: i64,
    client_name: String,
    due_date: String,
    balance: f64,
    currency: String,
    offset_days: i64,
    /// Why it would not go, when it would not: the client has no address.
    #[serde(skip_serializing_if = "Option::is_none")]
    problem: Option<String>,
}

/// An open invoice the run would never remind, and why.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstRunSkipped {
    number: i64,
    client_name: String,
    reason: &'static str,
}

/// `GET /api/settings/reminders/first-run`: what the next run would send with
/// reminders on, going by the payments already recorded. Nothing is synced,
/// sent or recorded.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstRun {
    enabled: bool,
    summary: String,
    reminders: Vec<FirstRunReminder>,
    skipped: Vec<FirstRunSkipped>,
    /// Open invoices turning reminders on would mark finished: past the last
    /// step of the former cadence.
    finished: Vec<FirstRunSkipped>,
}

async fn get_first_run(State(state): State<AppState>) -> ApiResult<Json<FirstRun>> {
    let (legacy, _) = legacy_offsets();
    let today = crate::clock::today();
    let first_run = with_conn(&state, move |conn| {
        let enabled = reminders_switched_on(conn)?;
        let policy = reminder_policy_turning_on(conn, legacy.as_deref())?;
        let report = preview_reminders(conn, &today, &policy)?;
        Ok(FirstRun {
            enabled,
            summary: policy.cadence().summary(),
            reminders: report
                .reminders
                .into_iter()
                .filter_map(|r| {
                    Some(FirstRunReminder {
                        offset_days: r.offset_days?,
                        problem: match r.state {
                            SendState::NotSent(reason) => Some(reason),
                            _ => None,
                        },
                        number: r.number,
                        client_name: r.client_name,
                        due_date: r.due_date,
                        balance: r.balance,
                        currency: r.currency,
                    })
                })
                .collect(),
            finished: report
                .skipped
                .iter()
                .filter(|s| s.reason == FINISHED)
                .map(|s| FirstRunSkipped {
                    number: s.number,
                    client_name: s.client_name.clone(),
                    reason: s.reason,
                })
                .collect(),
            skipped: report
                .skipped
                .into_iter()
                .filter(|s| s.reason != FINISHED)
                .map(|s| FirstRunSkipped {
                    number: s.number,
                    client_name: s.client_name,
                    reason: s.reason,
                })
                .collect(),
        })
    })
    .await?;
    Ok(Json(first_run))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EnabledRequest {
    enabled: bool,
}

/// `PUT /api/settings/reminders/enabled`: turn reminders on or off for these
/// books. Settles on the state asked for, so a repeat is a no-op. Turning them
/// on under a cadence with nothing in it is refused: there would be nothing to
/// send. Books that have sent reminders before pass over what fell while they
/// were off.
async fn put_enabled(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<EnabledRequest>,
) -> ApiResult<Json<ReminderSettings>> {
    let due = sample_due(None)?;
    let (legacy, warning) = legacy_offsets();
    let today = crate::clock::today();
    let settings = with_conn(&state, move |conn| {
        if !request.enabled {
            switch_reminders_off(conn)?;
        } else if reminder_policy_turning_on(conn, legacy.as_deref())?.is_empty() {
            return Err(crate::error::NigelError::Invalid(
                "The cadence has no reminders in it, so there would be nothing to send. Set a \
                 cadence first."
                    .to_string(),
            ));
        } else {
            refuse_adopting_blind(conn, &warning)?;
            switch_reminders_on(conn, legacy.as_deref(), &today)?;
        }
        settings_of(conn, legacy.as_deref(), warning, due)
    })
    .await?;
    Ok(Json(settings))
}

#[cfg(test)]
#[path = "reminders_tests.rs"]
mod tests;
