use serde::Deserialize;

use crate::error::{NigelError, Result};
use crate::invoicing::gateway::{CheckoutSessions, PaidSession, PaymentGateway, PaymentLink};
use crate::models::{Client, Invoice};

fn to_cents(amount: f64) -> i64 {
    (amount * 100.0).round() as i64
}

pub fn price_params(invoice: &Invoice) -> Vec<(String, String)> {
    vec![
        ("currency".into(), invoice.currency.to_lowercase()),
        ("unit_amount".into(), to_cents(invoice.total).to_string()),
        (
            "product_data[name]".into(),
            format!("Invoice #{}", invoice.number),
        ),
    ]
}

pub fn payment_link_params(price_id: &str, invoice: &Invoice) -> Vec<(String, String)> {
    vec![
        ("line_items[0][price]".into(), price_id.to_string()),
        ("line_items[0][quantity]".into(), "1".into()),
        ("metadata[invoice_id]".into(), invoice.number.to_string()),
    ]
}

const PAYMENT_LINKS_URL: &str = "https://api.stripe.com/v1/payment_links";

/// Where an update to one payment link goes. Stripe has no delete for these —
/// `active=false` is the whole of taking a link out of service.
pub fn payment_link_url(payment_link_id: &str) -> String {
    format!("{PAYMENT_LINKS_URL}/{payment_link_id}")
}

pub fn deactivate_params() -> Vec<(String, String)> {
    vec![("active".into(), "false".into())]
}

#[derive(Deserialize)]
struct SessionList {
    data: Vec<Session>,
}

#[derive(Deserialize)]
struct Session {
    id: String,
    status: String,
    payment_status: String,
    amount_total: i64,
    /// Unix seconds. `default` rather than required: a session missing one
    /// still carries money that has to be recorded.
    #[serde(default)]
    created: Option<i64>,
    /// The session's PaymentIntent, expanded to an object when asked for,
    /// otherwise its id.
    #[serde(default)]
    payment_intent: Option<serde_json::Value>,
}

/// Where an unpaid session's payment stands, from its PaymentIntent's status.
enum Unpaid {
    InProgress,
    Failed,
    Unreadable,
}

fn unpaid_state(payment_intent: Option<&serde_json::Value>) -> Unpaid {
    match payment_intent.and_then(|pi| pi["status"].as_str()) {
        Some("processing" | "requires_action" | "requires_confirmation" | "requires_capture")
        | Some("succeeded") => Unpaid::InProgress,
        Some("requires_payment_method" | "canceled") => Unpaid::Failed,
        _ => Unpaid::Unreadable,
    }
}

pub fn parse_paid_sessions(json: &str) -> Result<Vec<PaidSession>> {
    Ok(parse_checkout_sessions(json)?.paid)
}

/// A complete session is `paid` once the money has settled. One left
/// `unpaid` has a delayed method, such as a bank debit, behind it, and the
/// session never says whether that payment later failed: its PaymentIntent's
/// status does. A payment that failed (`requires_payment_method`) or was
/// cancelled carries no money; one Stripe gave no status for is unreadable.
pub fn parse_checkout_sessions(json: &str) -> Result<CheckoutSessions> {
    let list: SessionList =
        serde_json::from_str(json).map_err(|e| NigelError::Other(format!("stripe parse: {e}")))?;
    let mut sessions = CheckoutSessions::default();
    for s in list.data.into_iter().filter(|s| s.status == "complete") {
        let bucket = match s.payment_status.as_str() {
            "paid" => &mut sessions.paid,
            "unpaid" => match unpaid_state(s.payment_intent.as_ref()) {
                Unpaid::InProgress => &mut sessions.processing,
                Unpaid::Failed => continue,
                Unpaid::Unreadable => {
                    sessions.unreadable.push(s.id);
                    continue;
                }
            },
            _ => continue,
        };
        bucket.push(PaidSession {
            session_id: s.id,
            amount: s.amount_total as f64 / 100.0,
            paid_at: s.created,
        });
    }
    Ok(sessions)
}

fn ensure_success(status: reqwest::StatusCode, body: &str) -> Result<()> {
    if status.is_success() {
        return Ok(());
    }
    Err(NigelError::Other(format!("stripe {status}: {body}")))
}

fn required_str(value: &serde_json::Value, field: &str) -> Result<String> {
    value[field]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| NigelError::Other(format!("stripe response missing {field}")))
}

/// A 2xx is not the whole answer: Stripe echoes the updated payment link, and
/// the field this call exists to move is the one worth reading. A link that came
/// back still active is a failure the operator has to hear about, not a success.
fn deactivated_from_value(value: &serde_json::Value) -> Result<()> {
    match value["active"].as_bool() {
        Some(false) => Ok(()),
        Some(true) => Err(NigelError::Other(
            "stripe left the payment link active".into(),
        )),
        None => Err(NigelError::Other("stripe response missing active".into())),
    }
}

fn payment_link_from_value(value: &serde_json::Value) -> Result<PaymentLink> {
    Ok(PaymentLink {
        id: required_str(value, "id")?,
        url: required_str(value, "url")?,
    })
}

pub struct StripeClient {
    pub secret_key: String,
}

impl StripeClient {
    fn post_form(&self, url: &str, form: &[(String, String)]) -> Result<serde_json::Value> {
        let resp = crate::invoicing::http_client()
            .post(url)
            .bearer_auth(&self.secret_key)
            .form(form)
            .send()
            .map_err(|e| NigelError::Other(format!("stripe request: {e}")))?;
        let status = resp.status();
        let body = resp.text().map_err(|e| NigelError::Other(e.to_string()))?;
        ensure_success(status, &body)?;
        serde_json::from_str(&body).map_err(|e| NigelError::Other(e.to_string()))
    }
}

impl PaymentGateway for StripeClient {
    fn create_payment_link(&self, invoice: &Invoice, _client: &Client) -> Result<PaymentLink> {
        let price = self.post_form("https://api.stripe.com/v1/prices", &price_params(invoice))?;
        let price_id = required_str(&price, "id")?;
        let link = self.post_form(PAYMENT_LINKS_URL, &payment_link_params(&price_id, invoice))?;
        payment_link_from_value(&link)
    }

    fn deactivate_payment_link(&self, payment_link_id: &str) -> Result<()> {
        let updated = self.post_form(&payment_link_url(payment_link_id), &deactivate_params())?;
        deactivated_from_value(&updated)
    }

    fn paid_sessions(&self, payment_link_id: &str) -> Result<Vec<PaidSession>> {
        let (status, body) = self.get(&sessions_url(payment_link_id, false))?;
        ensure_success(status, &body)?;
        parse_paid_sessions(&body)
    }

    fn checkout_sessions(&self, payment_link_id: &str) -> Result<CheckoutSessions> {
        checkout_sessions_from(payment_link_id, |url| self.get(url))
    }
}

impl StripeClient {
    fn get(&self, url: &str) -> Result<(reqwest::StatusCode, String)> {
        let resp = crate::invoicing::http_client()
            .get(url)
            .bearer_auth(&self.secret_key)
            .send()
            .map_err(|e| NigelError::Other(format!("stripe request: {e}")))?;
        let status = resp.status();
        let body = resp.text().map_err(|e| NigelError::Other(e.to_string()))?;
        Ok((status, body))
    }
}

/// A payment link's checkout sessions. `expand_payments` asks for each
/// session's PaymentIntent too, which says how an unpaid bank payment stands
/// and needs a key that can read PaymentIntents; sync does without it.
pub fn sessions_url(payment_link_id: &str, expand_payments: bool) -> String {
    let expand = match expand_payments {
        true => "&expand%5B%5D=data.payment_intent",
        false => "",
    };
    format!(
        "https://api.stripe.com/v1/checkout/sessions?payment_link={payment_link_id}&limit=100{expand}"
    )
}

/// The sessions a void checks, through `fetch`. When Stripe refuses the
/// request with the PaymentIntents expanded, as it can for a restricted key
/// without that permission, it asks again without them: paid sessions are
/// still found, and unpaid ones read as unreadable.
pub fn checkout_sessions_from(
    payment_link_id: &str,
    fetch: impl Fn(&str) -> Result<(reqwest::StatusCode, String)>,
) -> Result<CheckoutSessions> {
    let (status, body) = fetch(&sessions_url(payment_link_id, true))?;
    if status.is_client_error() {
        let (status, body) = fetch(&sessions_url(payment_link_id, false))?;
        ensure_success(status, &body)?;
        return parse_checkout_sessions(&body);
    }
    ensure_success(status, &body)?;
    parse_checkout_sessions(&body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Invoice;

    fn inv() -> Invoice {
        Invoice {
            id: 1,
            number: 1248,
            client_id: 1,
            issue_date: "2026-08-04".into(),
            due_date: None,
            status: "draft".into(),
            currency: "USD".into(),
            subtotal: 250.0,
            tax: 0.0,
            total: 250.0,
            notes: None,
            terms: None,
            token: "t".into(),
            stripe_payment_link_id: None,
            stripe_payment_link_url: None,
            published_at: None,
            voided_at: None,
        }
    }

    #[test]
    fn price_params_are_lowercase_currency_and_cents() {
        let p = price_params(&inv());
        assert!(p.contains(&("currency".into(), "usd".into())));
        assert!(p.contains(&("unit_amount".into(), "25000".into())));
        assert!(p.iter().any(|(k, _)| k == "product_data[name]"));
    }

    #[test]
    fn payment_link_params_carry_invoice_metadata() {
        let p = payment_link_params("price_123", &inv());
        assert!(p.contains(&("line_items[0][price]".into(), "price_123".into())));
        assert!(p.contains(&("line_items[0][quantity]".into(), "1".into())));
        assert!(p.contains(&("metadata[invoice_id]".into(), "1248".into())));
    }

    #[test]
    fn ensure_success_rejects_non_2xx_and_keeps_stripe_message() {
        let err = ensure_success(
            reqwest::StatusCode::UNAUTHORIZED,
            r#"{"error":{"message":"Invalid API Key provided"}}"#,
        )
        .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("401"), "status missing from {msg:?}");
        assert!(
            msg.contains("Invalid API Key provided"),
            "stripe message missing from {msg:?}"
        );
    }

    #[test]
    fn ensure_success_accepts_2xx() {
        assert!(ensure_success(reqwest::StatusCode::OK, "{}").is_ok());
    }

    #[test]
    fn payment_link_from_value_requires_id_and_url() {
        let ok = serde_json::json!({"id": "plink_1", "url": "https://buy.stripe.com/x"});
        let link = payment_link_from_value(&ok).unwrap();
        assert_eq!(link.id, "plink_1");
        assert_eq!(link.url, "https://buy.stripe.com/x");

        assert!(payment_link_from_value(&serde_json::json!({"id": "plink_1"})).is_err());
        assert!(
            payment_link_from_value(&serde_json::json!({"url": "https://buy.stripe.com/x"}))
                .is_err()
        );
        assert!(payment_link_from_value(&serde_json::json!({})).is_err());
    }

    #[test]
    fn deactivate_posts_active_false_to_the_one_link() {
        assert_eq!(
            payment_link_url("plink_1"),
            "https://api.stripe.com/v1/payment_links/plink_1"
        );
        assert_eq!(
            deactivate_params(),
            vec![("active".to_string(), "false".to_string())]
        );
    }

    #[test]
    fn deactivated_from_value_reads_the_field_the_call_moves() {
        assert!(
            deactivated_from_value(&serde_json::json!({"id": "plink_1", "active": false})).is_ok()
        );

        let still_active =
            deactivated_from_value(&serde_json::json!({"id": "plink_1", "active": true}))
                .unwrap_err();
        assert!(
            still_active.to_string().contains("active"),
            "got: {still_active}"
        );
        assert!(deactivated_from_value(&serde_json::json!({"id": "plink_1"})).is_err());
    }

    #[test]
    fn parse_paid_sessions_filters_unpaid() {
        let json = r#"{"object":"list","data":[
            {"id":"cs_1","status":"complete","payment_status":"paid","amount_total":25000},
            {"id":"cs_2","status":"open","payment_status":"unpaid","amount_total":25000},
            {"id":"cs_3","status":"complete","payment_status":"no_payment_required","amount_total":0}
        ]}"#;
        let sessions = parse_paid_sessions(json).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id, "cs_1");
        assert_eq!(sessions[0].amount, 250.0);
    }

    #[test]
    fn a_complete_unpaid_session_is_in_progress_while_its_payment_is() {
        let json = r#"{"object":"list","data":[
            {"id":"cs_1","status":"complete","payment_status":"unpaid","amount_total":25000,
             "payment_intent":{"id":"pi_1","status":"processing"}},
            {"id":"cs_2","status":"open","payment_status":"unpaid","amount_total":25000,
             "payment_intent":{"id":"pi_2","status":"processing"}},
            {"id":"cs_3","status":"complete","payment_status":"paid","amount_total":5000,
             "payment_intent":{"id":"pi_3","status":"succeeded"}}
        ]}"#;
        let sessions = parse_checkout_sessions(json).unwrap();
        assert_eq!(sessions.processing.len(), 1);
        assert_eq!(sessions.processing[0].session_id, "cs_1");
        assert_eq!(sessions.paid.len(), 1);
        assert!(sessions.unreadable.is_empty());
        assert_eq!(parse_paid_sessions(json).unwrap().len(), 1);
    }

    fn unpaid(id: &str, payment_intent: &str) -> String {
        format!(
            r#"{{"id":"{id}","status":"complete","payment_status":"unpaid","amount_total":25000,"payment_intent":{payment_intent}}}"#
        )
    }

    fn sessions_of(rows: &[String]) -> CheckoutSessions {
        parse_checkout_sessions(&format!(
            r#"{{"object":"list","data":[{}]}}"#,
            rows.join(",")
        ))
        .unwrap()
    }

    #[test]
    fn sync_asks_for_sessions_alone_and_the_void_for_their_payments_too() {
        assert!(!sessions_url("plink_1", false).contains("expand"));
        assert!(sessions_url("plink_1", true).ends_with("&expand%5B%5D=data.payment_intent"));
    }

    #[test]
    fn a_void_asks_with_payments_expanded_and_without_once_that_is_refused() {
        let asked = std::cell::RefCell::new(Vec::new());
        let sessions = checkout_sessions_from("plink_1", |url| {
            asked.borrow_mut().push(url.to_string());
            Ok(match url.contains("expand") {
                true => (
                    reqwest::StatusCode::FORBIDDEN,
                    r#"{"error":{"type":"invalid_request_error"}}"#.into(),
                ),
                false => (
                    reqwest::StatusCode::OK,
                    format!(r#"{{"data":[{},{}]}}"#,
                        r#"{"id":"cs_1","status":"complete","payment_status":"paid","amount_total":5000,"payment_intent":"pi_1"}"#,
                        r#"{"id":"cs_2","status":"complete","payment_status":"unpaid","amount_total":5000,"payment_intent":"pi_2"}"#),
                ),
            })
        })
        .unwrap();
        assert_eq!(
            *asked.borrow(),
            [
                sessions_url("plink_1", true),
                sessions_url("plink_1", false)
            ]
        );
        assert_eq!(sessions.paid.len(), 1);
        assert_eq!(sessions.unreadable, ["cs_2"]);

        let once = std::cell::Cell::new(0);
        checkout_sessions_from("plink_1", |url| {
            once.set(once.get() + 1);
            assert!(url.contains("expand"));
            Ok((reqwest::StatusCode::OK, r#"{"data":[]}"#.into()))
        })
        .unwrap();
        assert_eq!(
            once.get(),
            1,
            "an accepted expanded request is the only one"
        );

        let err = checkout_sessions_from("plink_1", |_| {
            Ok((reqwest::StatusCode::INTERNAL_SERVER_ERROR, "down".into()))
        })
        .unwrap_err();
        assert!(err.to_string().contains("500"), "{err}");
    }

    #[test]
    fn a_failed_or_cancelled_bank_payment_carries_no_money() {
        for status in ["requires_payment_method", "canceled"] {
            let sessions = sessions_of(&[unpaid(
                "cs_1",
                &format!(r#"{{"id":"pi_1","status":"{status}"}}"#),
            )]);
            assert!(sessions.processing.is_empty(), "{status}");
            assert!(sessions.unreadable.is_empty(), "{status}");
            assert!(sessions.paid.is_empty(), "{status}");
        }
    }

    #[test]
    fn a_new_attempt_after_a_failed_one_is_in_progress() {
        let sessions = sessions_of(&[
            unpaid(
                "cs_1",
                r#"{"id":"pi_1","status":"requires_payment_method"}"#,
            ),
            unpaid("cs_2", r#"{"id":"pi_2","status":"processing"}"#),
        ]);
        assert_eq!(sessions.processing.len(), 1);
        assert_eq!(sessions.processing[0].session_id, "cs_2");
    }

    #[test]
    fn an_unpaid_session_whose_payment_status_cannot_be_read_is_unreadable() {
        let sessions = sessions_of(&[
            unpaid("cs_1", r#""pi_1""#),
            unpaid("cs_2", "null"),
            unpaid("cs_3", r#"{"id":"pi_3","status":"something_new"}"#),
        ]);
        assert!(sessions.processing.is_empty());
        assert_eq!(sessions.unreadable, ["cs_1", "cs_2", "cs_3"]);
    }

    #[test]
    fn parse_paid_sessions_carries_the_session_timestamp() {
        let json = r#"{"object":"list","data":[
            {"id":"cs_1","status":"complete","payment_status":"paid","amount_total":25000,"created":1767220200}
        ]}"#;
        let sessions = parse_paid_sessions(json).unwrap();
        assert_eq!(sessions[0].paid_at, Some(1_767_220_200));
    }

    /// A session without one is still a payment worth recording — the absence
    /// is a fact `sync` handles, not a parse failure.
    #[test]
    fn a_session_with_no_timestamp_still_parses_as_a_payment() {
        let json = r#"{"object":"list","data":[
            {"id":"cs_1","status":"complete","payment_status":"paid","amount_total":25000}
        ]}"#;
        let sessions = parse_paid_sessions(json).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id, "cs_1");
        assert_eq!(sessions[0].amount, 250.0);
        assert_eq!(sessions[0].paid_at, None);
    }
}
