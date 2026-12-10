use serde::{Deserialize, Serialize};

use crate::documents::model::{DocumentVersion, Recipient, RecipientRole};
use crate::invoicing::r2::{object_key, KeyPrefix};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ManifestState {
    Open,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestRecipient {
    pub token: String,
    pub role: RecipientRole,
    pub name: String,
}

/// What the Worker reads to decide whether a recipient may still respond.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub version: i64,
    pub checksum: String,
    pub state: ManifestState,
    pub recipients: Vec<ManifestRecipient>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResponseAction {
    Accept,
    RequestChanges,
}

/// One recipient's answer, as the Worker writes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentResponse {
    pub action: ResponseAction,
    pub version: i64,
    pub checksum: String,
    pub recipient_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typed_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consent: Option<bool>,
    #[serde(default)]
    pub note: Option<String>,
    pub received_at: String,
    #[serde(default)]
    pub ip: Option<String>,
    #[serde(default)]
    pub user_agent: Option<String>,
}

pub fn manifest_key(token: &str) -> String {
    object_key(KeyPrefix::Documents, token, "manifest.json")
}

pub fn response_key(token: &str, version: i64, recipient_token: &str) -> String {
    object_key(
        KeyPrefix::Documents,
        token,
        &format!("v{version}/{recipient_token}.json"),
    )
}

/// The manifest the Worker checks a response against. A CC is left out
/// whatever the caller passes, so a CC's token is never one the Worker accepts.
pub fn manifest_for(
    version: &DocumentVersion,
    recipients: &[Recipient],
    state: ManifestState,
) -> Manifest {
    Manifest {
        version: version.number,
        checksum: version.checksum.clone(),
        state,
        recipients: recipients
            .iter()
            .filter(|r| r.role.responds())
            .map(|r| ManifestRecipient {
                token: r.token.clone(),
                role: r.role,
                name: r.name.clone(),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifest_matches_the_spec_shape() {
        let m = Manifest {
            version: 2,
            checksum: "sha256:ab".into(),
            state: ManifestState::Open,
            recipients: vec![ManifestRecipient {
                token: "t1".into(),
                role: RecipientRole::Signer,
                name: "Pat Example".into(),
            }],
        };
        assert_eq!(
            serde_json::to_value(&m).unwrap(),
            serde_json::json!({
                "version": 2, "checksum": "sha256:ab", "state": "open",
                "recipients": [{ "token": "t1", "role": "signer", "name": "Pat Example" }]
            })
        );
    }

    #[test]
    fn a_worker_response_parses_both_actions() {
        let accept: DocumentResponse = serde_json::from_value(serde_json::json!({
            "action": "accept", "version": 2, "checksum": "sha256:ab", "recipientToken": "t1",
            "typedName": "Pat Example", "consent": true, "note": null,
            "receivedAt": "2026-10-05T17:04:11Z", "ip": "203.0.113.7", "userAgent": "UA"
        }))
        .unwrap();
        assert_eq!(accept.action, ResponseAction::Accept);
        assert_eq!(
            accept.title, None,
            "a response without a title parses as none"
        );
        let titled: DocumentResponse = serde_json::from_value(serde_json::json!({
            "action": "accept", "version": 2, "checksum": "sha256:ab", "recipientToken": "t1",
            "typedName": "Pat Example", "title": "Director of Operations", "consent": true,
            "receivedAt": "2026-10-05T17:04:11Z"
        }))
        .unwrap();
        assert_eq!(titled.title.as_deref(), Some("Director of Operations"));
        let changes: DocumentResponse = serde_json::from_value(serde_json::json!({
            "action": "request_changes", "version": 2, "checksum": "sha256:ab", "recipientToken": "t2",
            "note": "Fix the dates", "receivedAt": "2026-10-05T17:04:11Z"
        }))
        .unwrap();
        assert_eq!((changes.typed_name, changes.consent), (None, None));
    }

    #[test]
    fn a_cc_is_never_written_to_the_manifest() {
        let version = DocumentVersion {
            id: 1,
            document_id: 1,
            number: 1,
            file_path: String::new(),
            checksum: "sha256:ab".into(),
            sent_at: None,
            created_at: "2026-10-01".into(),
            client_name: None,
            executed_checksum: None,
            executed_public_checksum: None,
            email_greeting: None,
        };
        let person = |role, token: &str| Recipient {
            id: 1,
            version_id: 1,
            role,
            name: "Example".into(),
            email: "example@cedar.test".into(),
            token: token.into(),
            position: 0,
        };
        let m = manifest_for(
            &version,
            &[
                person(RecipientRole::Signer, "signer"),
                person(RecipientRole::Collaborator, "collab"),
                person(RecipientRole::Cc, "copied"),
            ],
            ManifestState::Open,
        );
        let tokens: Vec<&str> = m.recipients.iter().map(|r| r.token.as_str()).collect();
        assert_eq!(tokens, ["signer", "collab"]);
    }

    #[test]
    fn private_keys_sit_under_the_document_token() {
        assert_eq!(manifest_key("abc"), "d/abc/manifest.json");
        assert_eq!(response_key("abc", 2, "r1"), "d/abc/v2/r1.json");
    }
}
