//! Who each invoice's last send was emailed to.
//!
//! A send works out its recipients from the client's contacts at the moment it
//! goes, so the contacts alone cannot say who received an invoice sent last
//! month. The send writes the people it emailed here, and a void writes to
//! them. An invoice sent before this was recorded has no rows, and its void
//! falls back to the client's current contacts, saying so.

use rusqlite::{params, Connection};
use serde::Serialize;

use crate::error::Result;
use crate::invoicing::mailgun::format_address;

/// Whether a person was the email's To or one of its Cc.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SentRole {
    To,
    Cc,
}

impl SentRole {
    fn as_str(self) -> &'static str {
        match self {
            SentRole::To => "to",
            SentRole::Cc => "cc",
        }
    }
}

/// One person an invoice email went to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SentTo {
    pub role: SentRole,
    pub name: Option<String>,
    pub email: String,
}

impl SentTo {
    /// The person as a header value: `Name <address>`, or the bare address.
    pub fn address(&self) -> String {
        format_address(self.name.as_deref(), &self.email)
    }
}

/// Replace the record of who `invoice_id` was emailed to with `people`, the
/// recipients of the send that just went.
pub fn record_sent_to(
    conn: &Connection,
    invoice_id: i64,
    sent_on: &str,
    people: &[SentTo],
) -> Result<()> {
    let sent_on = crate::invoicing::invoices::validate_date(sent_on, "sent")?;
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "DELETE FROM invoice_send_recipients WHERE invoice_id = ?1",
        [invoice_id],
    )?;
    for (position, person) in people.iter().enumerate() {
        tx.execute(
            "INSERT INTO invoice_send_recipients (invoice_id, role, name, email, position, sent_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                invoice_id,
                person.role.as_str(),
                person.name,
                person.email,
                position as i64,
                sent_on
            ],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Who the last send of `invoice_id` went to, To first; empty when no send was
/// recorded. A record from a day other than the invoice's `published_at` is
/// ignored: the invoice was sent again by something that did not record it,
/// so the record no longer says who has the invoice.
pub fn last_sent_to(conn: &Connection, invoice_id: i64) -> Result<Vec<SentTo>> {
    let mut stmt = conn.prepare(
        "SELECT r.role, r.name, r.email FROM invoice_send_recipients r
         JOIN invoices i ON i.id = r.invoice_id
         WHERE r.invoice_id = ?1 AND r.sent_at = i.published_at
         ORDER BY r.role <> 'to', r.position, r.id",
    )?;
    let rows = stmt.query_map([invoice_id], |r| {
        let role: String = r.get(0)?;
        Ok(SentTo {
            role: if role == "to" {
                SentRole::To
            } else {
                SentRole::Cc
            },
            name: r.get(1)?,
            email: r.get(2)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{get_connection, init_db};
    use crate::invoicing::clients::add_client;
    use crate::invoicing::invoices::{create_invoice, mark_published, NewLineItem};
    use crate::migrations::run_migrations;

    fn seeded() -> (tempfile::TempDir, Connection, i64) {
        let dir = tempfile::tempdir().unwrap();
        let conn = get_connection(&dir.path().join("t.db")).unwrap();
        init_db(&conn).unwrap();
        run_migrations(&conn).unwrap();
        let client = add_client(&conn, "Acme", Some("ap@acme.test"), None, None).unwrap();
        let items = vec![NewLineItem {
            description: "W".into(),
            quantity: 1.0,
            unit_amount: 100.0,
        }];
        let id =
            create_invoice(&conn, client, "2026-11-02", None, "USD", &items, None, None).unwrap();
        (dir, conn, id)
    }

    fn person(role: SentRole, name: Option<&str>, email: &str) -> SentTo {
        SentTo {
            role,
            name: name.map(str::to_string),
            email: email.into(),
        }
    }

    #[test]
    fn a_later_send_replaces_who_the_invoice_was_sent_to() {
        let (_dir, conn, id) = seeded();
        assert!(last_sent_to(&conn, id).unwrap().is_empty());
        record_sent_to(
            &conn,
            id,
            "2026-11-02",
            &[
                person(SentRole::To, Some("Pat Example"), "pat@acme.test"),
                person(SentRole::Cc, None, "ops@acme.test"),
            ],
        )
        .unwrap();
        let later = [
            person(SentRole::To, None, "ap@acme.test"),
            person(SentRole::Cc, Some("Sam Example"), "sam@acme.test"),
        ];
        mark_published(&conn, id, "2026-11-09").unwrap();
        record_sent_to(&conn, id, "2026-11-09", &later).unwrap();
        assert_eq!(last_sent_to(&conn, id).unwrap(), later);
        assert_eq!(later[1].address(), "Sam Example <sam@acme.test>");
    }

    #[test]
    fn a_record_from_another_send_day_is_not_trusted() {
        let (_dir, conn, id) = seeded();
        mark_published(&conn, id, "2026-11-02").unwrap();
        record_sent_to(
            &conn,
            id,
            "2026-11-02",
            &[person(SentRole::To, None, "pat@acme.test")],
        )
        .unwrap();
        assert_eq!(last_sent_to(&conn, id).unwrap().len(), 1);
        // Sent again by a build that does not record who it went to.
        mark_published(&conn, id, "2026-11-20").unwrap();
        assert!(last_sent_to(&conn, id).unwrap().is_empty());
    }
}
