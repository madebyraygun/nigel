use std::path::Path;

use comfy_table::{Cell, Table};

use nigel_core::db::get_connection;
use nigel_core::documents::execute::RegeneratedRecord;
use nigel_core::documents::guards::{ensure_allowed, ensure_client_active_for_documents, Action};
use nigel_core::documents::kinds::{
    add_kind, deactivate_kind, list_kinds, reactivate_kind, rename_kind,
};
use nigel_core::documents::lifecycle::{
    notify_ccs_of_closing, republish_after_change, revise_with_republish, withdraw_with_teardown,
};
use nigel_core::documents::model::{
    parse_recipient, validate_moment, DocumentKind, DocumentListRow, DocumentRecord,
    DocumentStatus, DocumentVersion, Method, NewRecipient, RecipientRole, SignatureRole,
};
use nigel_core::documents::record::{
    record_countersign, record_decline, record_manual_accept, record_manual_change_request,
};
use nigel_core::documents::remind::{
    check_responses, due_today, preview_reminder, reminder_greeting, reminder_target,
    send_reminder, ReminderContext,
};
use nigel_core::documents::render::CcClosing;
use nigel_core::documents::replace::replace_draft_pdf;
use nigel_core::documents::send::{
    default_signer, preview_document_email, send_document_traced, with_carried_ccs, write_preview,
    DocumentSendFailure, SendContext,
};
use nigel_core::documents::store::{
    carried_over_ccs, document_record, file_document, get_document, latest_version, list_documents,
    version_file_missing, DocumentFilter, NewDocument,
};
use nigel_core::documents::sync::{sync_documents, DocumentSyncReport};
use nigel_core::documents::withdraw_notice::{
    check_before_withdrawal, notify_withdrawal, response_caution, withdrawal_addressees,
    withdrawal_audience, ResponseCheck, WithdrawalAudience, WithdrawalWords,
};
use nigel_core::error::{NigelError, Result};
use nigel_core::invoicing::cancellation::{
    clean_cancel_note, ensure_shown, note_caution, Addressee, CancellationEmails, Opening,
};
use nigel_core::invoicing::clients::{ensure_client_exists, get_client};
use nigel_core::invoicing::email_templates::EmailKind;
use nigel_core::invoicing::gateway::{DocumentPublisher, Mailer, ResponseSource, Unavailable};
use nigel_core::invoicing::greeting::{
    document_default, format_email_preview, resolve_greeting, GreetingKind,
};
use nigel_core::invoicing::wiring::{
    build_document_clients, company_name, complete_execution_configured, document_mailer_setup,
    document_publisher_setup, optional_document_publisher, optional_response_source,
    regenerate_signing_record_configured,
};
use nigel_core::settings::{
    derive_documents_base, documents_config, documents_status, get_data_dir, DocumentsConfig,
};
use rusqlite::Connection;

use crate::cli::invoice::publish_host;
use crate::cli::{confirm_or_refuse, DocumentKindsCommands};

pub fn add(client: i64, kind: &str, title: &str, file: &Path, today: &str) -> Result<()> {
    let pdf = std::fs::read(file)
        .map_err(|e| NigelError::Invalid(format!("Could not read {}: {e}", file.display())))?;
    let conn = get_connection(&get_data_dir().join("nigel.db"))?;
    let new = NewDocument {
        client_id: client,
        kind,
        title,
    };
    let id = file_document(&conn, &get_data_dir(), &new, &pdf, today)?;
    let document = get_document(&conn, id)?;
    let version = latest_version(&conn, id)?;
    println!(
        "Filed document #{id}: {} ({}, draft, {})",
        document.title, document.kind, version.checksum
    );
    Ok(())
}

pub fn kinds(command: Option<DocumentKindsCommands>) -> Result<()> {
    let conn = get_connection(&get_data_dir().join("nigel.db"))?;
    match command.unwrap_or(DocumentKindsCommands::List) {
        DocumentKindsCommands::List => {
            println!("{}", format_kind_list(&list_kinds(&conn, true)?));
        }
        DocumentKindsCommands::Add { name } => {
            let id = add_kind(&conn, &name)?;
            println!("Added document kind #{id}: {}", name.trim());
        }
        DocumentKindsCommands::Rename { id, name } => {
            rename_kind(&conn, id, &name)?;
            println!("Renamed document kind #{id} to {}", name.trim());
        }
        DocumentKindsCommands::Deactivate { id } => {
            deactivate_kind(&conn, id)?;
            println!("Deactivated document kind #{id}");
        }
        DocumentKindsCommands::Reactivate { id } => {
            reactivate_kind(&conn, id)?;
            println!("Reactivated document kind #{id}");
        }
    }
    Ok(())
}

pub fn format_kind_list(kinds: &[DocumentKind]) -> String {
    let mut table = Table::new();
    table.set_header(vec!["ID", "Name", "State"]);
    for kind in kinds {
        table.add_row(vec![
            Cell::new(kind.id),
            Cell::new(&kind.name),
            Cell::new(if kind.active { "active" } else { "inactive" }),
        ]);
    }
    table.to_string()
}

pub fn list(client: Option<i64>, status: Option<&str>, kind: Option<&str>) -> Result<()> {
    let conn = get_connection(&get_data_dir().join("nigel.db"))?;
    if let Some(id) = client {
        ensure_client_exists(&conn, id)?;
    }
    let filter = DocumentFilter {
        client_id: client,
        status: status.map(parse_status).transpose()?,
        kind: kind.map(str::to_string),
    };
    println!("{}", format_document_list(&list_documents(&conn, &filter)?));
    Ok(())
}

pub fn show(id: i64) -> Result<()> {
    let conn = get_connection(&get_data_dir().join("nigel.db"))?;
    let data_dir = get_data_dir();
    let record = document_record(&conn, id)?;
    println!(
        "{}",
        format_document_show(&record, |v| version_file_missing(&data_dir, v))
    );
    Ok(())
}

pub fn preview(id: i64, output_dir: Option<&str>) -> Result<()> {
    let data_dir = get_data_dir();
    let conn = get_connection(&data_dir.join("nigel.db"))?;
    let out = match output_dir {
        Some(dir) => Path::new(dir).to_path_buf(),
        None => data_dir.join("previews"),
    };
    let config = documents_config();
    let files = write_preview(
        &conn,
        &data_dir,
        id,
        &company_name(&conn),
        config.document_response_url.as_deref(),
        &out,
    )?;
    for page in &files.pages {
        println!("{}", page.display());
    }
    println!("{}", files.pdf.display());
    Ok(())
}

/// The send's recipients, and a note for each carried-over CC left out. `cc`
/// of `None` copies whoever the last sent version copied, which carries the
/// CCs over a revise; `Some(&[])` copies nobody.
pub(crate) fn resolve_recipients(
    conn: &Connection,
    document_id: i64,
    client_id: i64,
    signer: Option<&str>,
    collaborators: &[String],
    cc: Option<&[String]>,
) -> Result<(Vec<NewRecipient>, Vec<String>)> {
    let signer = match signer {
        Some(raw) => parse_recipient(raw, RecipientRole::Signer)?,
        None => default_signer(conn, client_id)?,
    };
    let mut recipients = vec![signer];
    for raw in collaborators {
        recipients.push(parse_recipient(raw, RecipientRole::Collaborator)?);
    }
    match cc {
        Some(cc) => {
            for raw in cc {
                recipients.push(parse_recipient(raw, RecipientRole::Cc)?);
            }
            Ok((recipients, Vec::new()))
        }
        None => Ok(with_carried_ccs(
            recipients,
            carried_over_ccs(conn, document_id)?,
        )),
    }
}

pub fn format_send_summary(
    title: &str,
    client: &str,
    version: i64,
    recipients: &[NewRecipient],
    publish_host: Option<&str>,
    response_form: bool,
) -> String {
    let mut out = format!("Document: {title} ({client}), version {version}\nRecipients:\n");
    for r in recipients {
        out.push_str(&format!(
            "  {} <{}> ({})\n",
            r.name,
            r.email,
            r.role.as_str()
        ));
    }
    let host = match publish_host {
        Some(host) => format!("publishes each recipient's page and the PDF to {host}"),
        None => "publishes each recipient's page and the PDF".to_string(),
    };
    let has_collaborators = recipients
        .iter()
        .any(|r| r.role == RecipientRole::Collaborator);
    let response = if response_form && has_collaborators {
        "The signer can accept or request changes on their page; collaborators can request changes."
    } else if response_form {
        "The signer can accept or request changes on their page."
    } else {
        "There is no response form configured, so recipients can only read it."
    };
    let copied = if recipients.iter().any(|r| r.role == RecipientRole::Cc) {
        " Each CC gets a read-only page and is emailed when it is sent, signed, declined or withdrawn."
    } else {
        ""
    };
    out.push_str(&format!(
        "Sending {host} and emails each their own link. {response}{copied} This cannot be undone."
    ));
    out
}

fn send_publish_host(config: &DocumentsConfig) -> Option<String> {
    derive_documents_base(
        config.documents_base_url.as_deref(),
        config.invoicing.public_base_url.as_deref(),
    )
    .as_deref()
    .and_then(publish_host)
}

pub(crate) fn send_with<P: DocumentPublisher, M: Mailer, R: ResponseSource>(
    conn: &Connection,
    id: i64,
    recipients: &[NewRecipient],
    ctx: &SendContext<'_>,
    publisher: &P,
    mailer: &M,
    source: &R,
) -> Result<String> {
    let outcome = match send_document_traced(conn, id, recipients, ctx, publisher, mailer, source) {
        Ok(outcome) => outcome,
        Err(failure) => {
            eprintln!("{}", format_send_failure(&failure));
            return Err(failure.source);
        }
    };
    let mut out = format!("Sent document #{id} v{}:\n", outcome.version);
    for link in &outcome.links {
        out.push_str(&format!(
            "  {:<12}  {} <{}>  {}\n",
            link.role.as_str(),
            link.name,
            link.email,
            link.url
        ));
    }
    for warning in &outcome.warnings {
        out.push_str(&format!("notice: {warning}\n"));
    }
    Ok(out.trim_end().to_string())
}

pub fn format_send_failure(failure: &DocumentSendFailure) -> String {
    let mut out = format!(
        "Sending the document failed at the {} step; the version is unsent.",
        failure.step.as_str()
    );
    if !failure.emailed.is_empty() {
        out.push_str(&format!(
            "\nAlready emailed: {}. Their links are no longer live; tell them to disregard that email.",
            failure.emailed.join(", ")
        ));
    }
    for warning in &failure.cleanup_warnings {
        out.push('\n');
        out.push_str(warning);
    }
    out
}

/// `message` is the greeting asked for on the command line: `None` sends the
/// saved default, an empty string sends none.
#[allow(clippy::too_many_arguments)]
pub fn send(
    id: i64,
    signer: Option<&str>,
    collaborators: &[String],
    cc: Option<&[String]>,
    yes: bool,
    message: Option<String>,
    today: &str,
) -> Result<()> {
    let data_dir = get_data_dir();
    let conn = get_connection(&data_dir.join("nigel.db"))?;
    let document = get_document(&conn, id)?;
    ensure_allowed(id, document.status, Action::Send)?;
    ensure_client_active_for_documents(&conn, document.client_id)?;
    let version = latest_version(&conn, id)?;
    let client = get_client(&conn, document.client_id)?;
    let (recipients, carried_notes) =
        resolve_recipients(&conn, id, document.client_id, signer, collaborators, cc)?;
    for note in &carried_notes {
        eprintln!("notice: {}", printable(note));
    }
    let greeting = resolve_greeting(
        message.as_deref(),
        &document_default(&conn)?,
        GreetingKind::Document,
    )?;

    let config = documents_config();
    let status = documents_status(&config);
    if !status.missing.is_empty() {
        return Err(NigelError::Invalid(format!(
            "Sending documents is not configured: missing {} (set each one in settings.json or the matching NIGEL_ env var)",
            status.missing.join(", ")
        )));
    }
    let host = send_publish_host(&config);
    let company = company_name(&conn);
    let clients = build_document_clients(config, &company)?;
    for warning in clients.warnings() {
        eprintln!("notice: {warning}");
    }

    let email = preview_document_email(
        &conn,
        &data_dir,
        id,
        &recipients,
        &company,
        greeting.as_deref(),
    )?;

    if yes {
        print!("{}", format_email_preview(&email));
    } else {
        confirm_unless_piped(id)?;
        print!("{}", format_email_preview(&email));
        println!(
            "{}",
            format_send_summary(
                &document.title,
                &client.name,
                version.number,
                &recipients,
                host.as_deref(),
                clients.response_url().is_some(),
            )
        );
        if !confirm_or_refuse("Send it? [y/N]", "", false)? {
            println!("Aborted.");
            return Ok(());
        }
    }

    let ctx = SendContext {
        data_dir: &data_dir,
        company: &company,
        response_url: clients.response_url(),
        today,
        greeting: greeting.as_deref(),
        expected_checksum: Some(&version.checksum),
    };
    let out = send_with(
        &conn,
        id,
        &recipients,
        &ctx,
        clients.publisher(),
        clients.mail(),
        clients.source(),
    )?;
    println!("{out}");
    Ok(())
}

pub(crate) fn remind_with<M: Mailer>(
    conn: &Connection,
    id: i64,
    ctx: &ReminderContext<'_>,
    mailer: &M,
) -> Result<String> {
    let outcome = send_reminder(conn, id, ctx, mailer)?;
    let mut out = format!("Reminded about document #{id} v{}:\n", outcome.version);
    for link in &outcome.reminded {
        out.push_str(&format!(
            "  {:<12}  {} <{}>  {}\n",
            link.role.as_str(),
            link.name,
            link.email,
            link.url
        ));
    }
    for warning in &outcome.warnings {
        out.push_str(&format!("notice: {warning}\n"));
    }
    Ok(out.trim_end().to_string())
}

/// What confirming a reminder does, under its preview.
pub fn format_remind_summary(title: &str, version: i64, sent_on: &str, people: usize) -> String {
    let whom = if people == 1 {
        "the 1 person".to_string()
    } else {
        format!("the {people} people")
    };
    format!(
        "Document: {title}, version {version}, sent {sent_on}\nThis emails {whom} above the link they were already sent. Nothing is republished and the pages stay as they are."
    )
}

/// `message` is the greeting asked for on the command line: `None` uses the
/// greeting the version was sent with, or the saved document greeting when
/// it was sent with none; an empty string is none.
pub fn remind(id: i64, yes: bool, message: Option<String>, today: &str) -> Result<()> {
    let conn = get_connection(&get_data_dir().join("nigel.db"))?;
    let greeting = reminder_greeting(&conn, &reminder_target(&conn, id)?, message.as_deref())?;
    let config = documents_config();
    let company = company_name(&conn);
    let publisher = document_publisher_setup(&config).map_err(|u| {
        NigelError::Invalid(format!(
            "Reminders link to the document's pages, but {}; {}.",
            u.why(),
            u.fix()
        ))
    })?;
    let (mailer, cautions) = document_mailer_setup(&config, &company).map_err(|u| {
        NigelError::Invalid(format!(
            "Reminders are emailed, but {}; {}.",
            u.why(),
            u.fix()
        ))
    })?;
    for caution in cautions {
        eprintln!("notice: {caution}");
    }

    let source = optional_response_source(&config);
    let checked = check_responses(&conn, id, &company, source.as_ref(), Some(&publisher))?;
    for response in checked.recorded.iter().chain(&checked.refused) {
        eprintln!("notice: {}", printable(response));
    }
    for warning in &checked.warnings {
        eprintln!("notice: {}", printable(warning));
    }
    if !checked.recorded.is_empty() {
        crate::cli::notify::deliver(&conn);
    }
    let (target, skipped) = due_today(&conn, id, today)?;
    for note in &skipped {
        eprintln!("notice: {}", printable(note));
    }

    let email = preview_reminder(&conn, id, &company, greeting.as_deref(), today)?;
    print!("{}", format_email_preview(&email));
    if !yes {
        let sent_on = target.version.sent_at.as_deref().map_or("", date_part);
        println!(
            "{}",
            format_remind_summary(
                &target.document.title,
                target.version.number,
                sent_on,
                target.recipients.len(),
            )
        );
        let refusal =
            format!("Refusing to remind about document #{id} without confirmation. Pass --yes.");
        if !confirm_or_refuse("Send the reminder? [y/N]", &refusal, false)? {
            println!("Aborted.");
            return Ok(());
        }
    }

    let ctx = ReminderContext {
        company: &company,
        documents_base: publisher.public_base(),
        today,
        greeting: greeting.as_deref(),
    };
    println!("{}", remind_with(&conn, id, &ctx, &mailer)?);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn revise_with<P: DocumentPublisher, R: ResponseSource>(
    conn: &Connection,
    data_dir: &Path,
    id: i64,
    pdf: &[u8],
    today: &str,
    company: &str,
    publisher: Option<&P>,
    source: Option<&R>,
) -> Result<(String, Vec<String>)> {
    let outcome =
        revise_with_republish(conn, data_dir, id, pdf, today, company, publisher, source)?;
    Ok((
        format!(
            "Revised document #{id}: version {} is a draft.",
            outcome.version
        ),
        outcome.warnings,
    ))
}

/// A withdrawal worked out before it is confirmed: the email's words, who it
/// goes to, and whether the online responses were checked.
pub(crate) struct WithdrawPlan {
    pub note: Option<String>,
    pub opening: Opening,
    /// Everyone on the latest sent version; `None` when none was sent.
    pub audience: Option<WithdrawalAudience>,
    pub check: ResponseCheck,
    pub email: bool,
    /// `--skip-response-check`: go ahead when the responses cannot be checked.
    pub skip_response_check: bool,
}

impl WithdrawPlan {
    fn people(&self) -> Vec<Addressee> {
        self.audience
            .as_ref()
            .map(WithdrawalAudience::addressees)
            .unwrap_or_default()
    }

    fn emails_someone(&self) -> bool {
        self.email && !self.people().is_empty()
    }

    /// The lines a confirmation shows about the emails.
    pub fn confirmation(&self, conn: &Connection, args: &crate::cli::CancelArgs) -> Vec<String> {
        let mut out = self.check.recorded();
        out.extend(self.check.caution());
        out.push(crate::cli::format_cancel_recipients(
            &if self.email {
                self.people()
            } else {
                Vec::new()
            },
            args.no_email,
            "it was never sent",
            &self.opening,
            self.note.as_deref(),
        ));
        if self.emails_someone() {
            if self.note.is_some() {
                out.extend(note_caution(
                    conn,
                    &[EmailKind::DocumentWithdrawn, EmailKind::CcWithdrawn],
                ));
            }
            if !self.check.checked() {
                out.extend(response_caution(conn));
            }
        }
        out
    }
}

/// Check everything a withdrawal needs before it is confirmed, fetching the
/// online responses first. A response that has moved the document past
/// withdrawing refuses here; responses that cannot be fetched refuse unless
/// `--skip-response-check` was given.
pub(crate) fn plan_withdraw<R: ResponseSource, P: DocumentPublisher>(
    conn: &Connection,
    id: i64,
    company: &str,
    args: &crate::cli::CancelArgs,
    source: Option<&R>,
    publisher: Option<&P>,
) -> Result<WithdrawPlan> {
    let note = clean_cancel_note(args.note.as_deref())?;
    let opening = Opening::from_request(args.message.as_deref(), GreetingKind::Document)?;
    let audience = withdrawal_audience(conn, id)?;
    let check = check_before_withdrawal(conn, id, company, source, publisher)?.or_refuse(
        id,
        args.skip_response_check,
        SKIP_RESPONSE_CHECK,
    )?;
    Ok(WithdrawPlan {
        note,
        opening,
        audience,
        check,
        email: !args.no_email,
        skip_response_check: args.skip_response_check,
    })
}

const SKIP_RESPONSE_CHECK: &str = "pass --skip-response-check to withdraw it anyway";

/// The withdrawal a confirmation agreed to: the responses are checked again,
/// since one may have arrived while the prompt waited, and it is refused when
/// who it would email has changed since `plan` was shown; then it is
/// committed, torn down and emailed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn withdraw_with<P: DocumentPublisher, R: ResponseSource, M: Mailer>(
    conn: &Connection,
    id: i64,
    today: &str,
    company: &str,
    plan: &WithdrawPlan,
    publisher: Option<&P>,
    source: Option<&R>,
    mailer: std::result::Result<&M, &Unavailable>,
) -> Result<(String, Vec<String>, CancellationEmails)> {
    let check = check_before_withdrawal(conn, id, company, source, publisher)?.or_refuse(
        id,
        plan.skip_response_check,
        SKIP_RESPONSE_CHECK,
    )?;
    if plan.email {
        let shown: Vec<String> = plan.people().into_iter().map(|a| a.email).collect();
        ensure_shown(&shown, &withdrawal_addressees(conn, id)?)?;
    }
    let mut warnings = check.recorded();
    warnings.extend(withdraw_with_teardown(
        conn, id, today, company, publisher, source,
    )?);
    let emails = match plan.email {
        true => notify_withdrawal(
            conn,
            id,
            plan.audience.as_ref(),
            &WithdrawalWords {
                company,
                greeting: plan.opening.as_greeting(),
                note: plan.note.as_deref(),
                responses_checked: check.checked(),
            },
            publisher,
            mailer,
        ),
        false => CancellationEmails::skipped(!plan.people().is_empty()),
    };
    Ok((format!("Withdrew document #{id}."), warnings, emails))
}

/// Record a decline, republish the pages, and tell the people copied on it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn decline_with<P: DocumentPublisher, R: ResponseSource, M: Mailer>(
    conn: &Connection,
    id: i64,
    note: Option<&str>,
    date: &str,
    company: &str,
    publisher: Option<&P>,
    source: Option<&R>,
    mailer: std::result::Result<&M, &Unavailable>,
) -> Result<Vec<String>> {
    record_decline(conn, id, note, date)?;
    let mut warnings = republish_after_change(conn, id, company, publisher, source);
    warnings.extend(notify_ccs_of_closing(
        conn,
        id,
        company,
        CcClosing::Declined,
        publisher,
        mailer,
    ));
    Ok(warnings)
}

pub fn replace(id: i64, file: &Path, today: &str) -> Result<()> {
    let pdf = std::fs::read(file)
        .map_err(|e| NigelError::Invalid(format!("Could not read {}: {e}", file.display())))?;
    let data_dir = get_data_dir();
    let conn = get_connection(&data_dir.join("nigel.db"))?;
    println!("{}", replace_with(&conn, &data_dir, id, &pdf, today)?);
    Ok(())
}

pub(crate) fn replace_with(
    conn: &Connection,
    data_dir: &Path,
    id: i64,
    pdf: &[u8],
    today: &str,
) -> Result<String> {
    let outcome = replace_draft_pdf(conn, data_dir, id, pdf, today)?;
    let document = get_document(conn, id)?;
    Ok(format!(
        "Replaced the PDF of document #{id}: {} (version {}, draft, {})",
        document.title, outcome.version, outcome.checksum
    ))
}

pub fn revise(id: i64, file: &Path, today: &str) -> Result<()> {
    let pdf = std::fs::read(file)
        .map_err(|e| NigelError::Invalid(format!("Could not read {}: {e}", file.display())))?;
    let data_dir = get_data_dir();
    let conn = get_connection(&data_dir.join("nigel.db"))?;
    let config = documents_config();
    let publisher = optional_document_publisher(&config);
    let source = optional_response_source(&config);
    let (message, warnings) = revise_with(
        &conn,
        &data_dir,
        id,
        &pdf,
        today,
        &company_name(&conn),
        publisher.as_ref(),
        source.as_ref(),
    )?;
    println!("{message}");
    for warning in warnings {
        eprintln!("{warning}");
    }
    Ok(())
}

pub fn withdraw(id: i64, yes: bool, args: &crate::cli::CancelArgs, today: &str) -> Result<()> {
    let conn = get_connection(&get_data_dir().join("nigel.db"))?;
    let document = get_document(&conn, id)?;
    ensure_allowed(id, document.status, Action::Withdraw)?;
    let config = documents_config();
    let publisher = optional_document_publisher(&config);
    let source = optional_response_source(&config);
    let company = company_name(&conn);
    let plan = plan_withdraw(
        &conn,
        id,
        &company,
        args,
        source.as_ref(),
        publisher.as_ref(),
    )?;
    println!(
        "Withdraw document #{id} ({})? Its pages are replaced with a withdrawn notice and this cannot be undone.",
        document.title
    );
    for line in plan.confirmation(&conn, args) {
        println!("{line}");
    }
    let refusal = format!("Refusing to withdraw document #{id} without confirmation. Pass --yes.");
    if !confirm_or_refuse("Withdraw it? [y/N]", &refusal, yes)? {
        println!("Aborted.");
        return Ok(());
    }
    let mailer = document_mailer_setup(&config, &company);
    if let (true, Ok((_, cautions))) = (plan.emails_someone(), &mailer) {
        for caution in cautions {
            eprintln!("notice: {caution}");
        }
    }
    let (message, warnings, emails) = withdraw_with(
        &conn,
        id,
        today,
        &company,
        &plan,
        publisher.as_ref(),
        source.as_ref(),
        mailer.as_ref().map(|(mail, _)| mail),
    )?;
    println!("{message}");
    for warning in warnings {
        eprintln!("{warning}");
    }
    crate::cli::print_cancel_emails(&emails);
    Ok(())
}

fn record_then_republish(
    id: i64,
    date: &str,
    record: impl FnOnce(&Connection, &str) -> Result<()>,
) -> Result<()> {
    let date = validate_moment(date, "date")?;
    let conn = get_connection(&get_data_dir().join("nigel.db"))?;
    record(&conn, &date)?;
    match get_document(&conn, id) {
        Ok(document) => println!("Recorded: document #{id} is {}.", document.status.as_str()),
        Err(e) => {
            println!("Recorded: document #{id}.");
            eprintln!("Warning: could not reload the document ({e}).");
        }
    }
    let config = documents_config();
    let publisher = optional_document_publisher(&config);
    let source = optional_response_source(&config);
    for warning in republish_after_change(
        &conn,
        id,
        &company_name(&conn),
        publisher.as_ref(),
        source.as_ref(),
    ) {
        eprintln!("{warning}");
    }
    crate::cli::notify::deliver(&conn);
    Ok(())
}

pub use nigel_core::fmt::printable;

pub fn format_sync_failures(report: &DocumentSyncReport) -> Vec<String> {
    report
        .failures
        .iter()
        .map(|failure| {
            format!(
                "notice: document sync failed for #{}: {}",
                failure.document_id,
                printable(&failure.message)
            )
        })
        .collect()
}

/// The notices the launch sync prints before the command the operator asked
/// for: each failed document, each refused response, each republish warning,
/// and the count of responses recorded.
pub fn format_launch_sync_notices(report: &DocumentSyncReport) -> Vec<String> {
    let mut notices = format_sync_failures(report);
    for line in &report.lines {
        for refused in &line.refused {
            notices.push(format!(
                "notice: document #{}: {}",
                line.document_id,
                printable(refused)
            ));
        }
        for warning in &line.warnings {
            notices.push(format!("notice: {}", printable(warning)));
        }
    }
    if report.recorded > 0 {
        notices.push(format!(
            "notice: recorded {} new document response(s)",
            report.recorded
        ));
    }
    notices
}

pub fn format_sync_report(report: &DocumentSyncReport) -> String {
    let mut out = String::new();
    for line in &report.lines {
        let title = printable(&line.title);
        if line.recorded.is_empty() {
            out.push_str(&format!(
                "#{} {title}: no new responses ({})\n",
                line.document_id,
                line.status.as_str()
            ));
        }
        for recorded in &line.recorded {
            out.push_str(&format!(
                "#{} {title}: {} → {}\n",
                line.document_id,
                printable(recorded),
                line.status.as_str()
            ));
        }
        for refused in &line.refused {
            out.push_str(&format!("  refused: {}\n", printable(refused)));
        }
        for warning in &line.warnings {
            out.push_str(&format!("  warning: {}\n", printable(warning)));
        }
    }
    out.push_str(&format!("Recorded {} new response(s)", report.recorded));
    out
}

pub(crate) fn sync_with<R: ResponseSource, P: DocumentPublisher>(
    conn: &Connection,
    company: &str,
    source: &R,
    publisher: Option<&P>,
) -> Result<String> {
    let report = sync_documents(conn, company, source, publisher, None)?;
    for notice in format_sync_failures(&report) {
        eprintln!("{notice}");
    }
    Ok(format_sync_report(&report))
}

pub fn sync() -> Result<()> {
    let config = documents_config();
    if !documents_status(&config).sync_configured {
        return Err(NigelError::Invalid(
            "Document sync is not configured: set r2_account_id, r2_access_key, r2_secret_key and r2_private_bucket (in settings.json or the matching NIGEL_ env var)"
                .into(),
        ));
    }
    let conn = get_connection(&get_data_dir().join("nigel.db"))?;
    let publisher = optional_document_publisher(&config);
    let Some(source) = optional_response_source(&config) else {
        return Err(NigelError::Invalid(
            "Document sync is not configured".into(),
        ));
    };
    let synced = sync_with(&conn, &company_name(&conn), &source, publisher.as_ref());
    if let Ok(report) = &synced {
        println!("{report}");
    }
    // Notices queued by any earlier run go out even when this sync failed.
    crate::cli::notify::deliver(&conn);
    synced.map(|_| ())
}

pub fn accept(id: i64, name: &str, title: Option<&str>, date: &str) -> Result<()> {
    record_then_republish(id, date, |conn, at| {
        record_manual_accept(conn, id, name, title, at)
    })
}

pub fn request_changes(id: i64, name: &str, note: &str, date: &str) -> Result<()> {
    record_then_republish(id, date, |conn, at| {
        record_manual_change_request(conn, id, name, note, at)
    })
}

pub fn decline(id: i64, note: Option<&str>, date: &str) -> Result<()> {
    let date = validate_moment(date, "date")?;
    let conn = get_connection(&get_data_dir().join("nigel.db"))?;
    let config = documents_config();
    let company = company_name(&conn);
    let publisher = optional_document_publisher(&config);
    let source = optional_response_source(&config);
    let mailer = document_mailer_setup(&config, &company);
    let warnings = decline_with(
        &conn,
        id,
        note,
        &date,
        &company,
        publisher.as_ref(),
        source.as_ref(),
        mailer.as_ref().map(|(mail, _)| mail),
    )?;
    println!("Recorded: document #{id} is declined.");
    for warning in warnings {
        eprintln!("{warning}");
    }
    crate::cli::notify::deliver(&conn);
    Ok(())
}

/// Countersign, then publish the signing record, republish the pages and
/// email the signed copy. Everything after the countersignature is a warning
/// when it fails, never an error.
pub fn countersign(id: i64, name: &str, title: Option<&str>, date: &str) -> Result<()> {
    let date = validate_moment(date, "date")?;
    let data_dir = get_data_dir();
    let conn = get_connection(&data_dir.join("nigel.db"))?;
    record_countersign(&conn, id, name, title, &date)?;
    println!("Recorded: document #{id} is executed.");
    let warnings = complete_execution_configured(
        &conn,
        &data_dir,
        id,
        &company_name(&conn),
        &documents_config(),
    );
    for warning in warnings {
        eprintln!("{}", printable(&warning));
    }
    Ok(())
}

pub fn signing_record(id: i64) -> Result<()> {
    let data_dir = get_data_dir();
    let conn = get_connection(&data_dir.join("nigel.db"))?;
    let regenerated = regenerate_signing_record_configured(
        &conn,
        &data_dir,
        id,
        &company_name(&conn),
        &documents_config(),
    )?;
    let (lines, outcome) = report_regenerated(id, &regenerated);
    for line in lines {
        println!("{line}");
    }
    for warning in &regenerated.warnings {
        eprintln!("{}", printable(warning));
    }
    outcome
}

/// What `document signing-record` prints, and whether it failed: a record that
/// R2 was configured to take and did not is an error, so a script sees it.
pub fn report_regenerated(id: i64, regenerated: &RegeneratedRecord) -> (Vec<String>, Result<()>) {
    let mut lines = vec![format!(
        "Wrote the signing record for document #{id}: {}",
        regenerated.path.display()
    )];
    if let Some(path) = &regenerated.executed_path {
        lines.push(format!(
            "Wrote the executed copy, the signed PDF with the record appended: {}",
            path.display()
        ));
    }
    if regenerated.published {
        lines.push(format!("Published it as {}.", regenerated.filename));
    } else if regenerated
        .unavailable
        .as_ref()
        .is_some_and(|u| !u.is_configured())
    {
        lines.push("Wrote it locally; R2 is not configured, so it was not published.".into());
    }
    if regenerated.executed_published {
        lines.push("Published the executed copy beside it.".into());
    }
    let outcome = if regenerated.failed() {
        let what = if regenerated.published {
            "executed copy"
        } else {
            "signing record"
        };
        Err(NigelError::Other(format!(
            "The {what} for document #{id} was not published."
        )))
    } else {
        Ok(())
    };
    (lines, outcome)
}

fn confirm_unless_piped(id: i64) -> Result<()> {
    use std::io::IsTerminal;
    if std::io::stdin().is_terminal() {
        return Ok(());
    }
    Err(NigelError::Other(format!(
        "Refusing to send document #{id} without confirmation. Pass --yes."
    )))
}

fn parse_status(value: &str) -> Result<DocumentStatus> {
    DocumentStatus::parse(value).ok_or_else(|| {
        let valid: Vec<&str> = DocumentStatus::ALL.iter().map(|s| s.as_str()).collect();
        NigelError::Invalid(format!(
            "Unknown status: {value}. Use one of: {}.",
            valid.join(", ")
        ))
    })
}

pub fn format_document_list(rows: &[DocumentListRow]) -> String {
    let mut table = Table::new();
    table.set_header(vec![
        "ID", "Title", "Kind", "Client", "Status", "Version", "Sent", "Updated",
    ]);
    for row in rows {
        table.add_row(vec![
            Cell::new(row.id),
            Cell::new(&row.title),
            Cell::new(&row.kind),
            Cell::new(row.client_name.as_deref().unwrap_or("")),
            Cell::new(row.status.as_str()),
            Cell::new(format!("v{}", row.latest_version)),
            Cell::new(row.sent_at.as_deref().unwrap_or("")),
            Cell::new(date_part(&row.updated_at)),
        ]);
    }
    table.to_string()
}

fn date_part(moment: &str) -> &str {
    moment.get(..10).unwrap_or(moment)
}

fn push_note(out: &mut String, note: &str) {
    for line in note.lines() {
        out.push_str("    | ");
        out.push_str(&printable(line));
        out.push('\n');
    }
}

fn evidence(method: Method, ip: Option<&str>) -> String {
    match (method, ip) {
        (Method::Online, Some(ip)) => format!(", ip {ip}"),
        _ => String::new(),
    }
}

pub fn format_document_show(
    record: &DocumentRecord,
    file_missing: impl Fn(&DocumentVersion) -> bool,
) -> String {
    let document = &record.document;
    let mut out = format!(
        "Document #{}  [{}]  {}\nTitle:    {}\nClient:   {}\nFiled:    {}\n",
        document.id,
        document.status.as_str(),
        printable(&document.kind),
        printable(&document.title),
        printable(&record.client_name),
        date_part(&document.created_at),
    );
    if let Some(declined_at) = &document.declined_at {
        out.push_str(&format!("Declined: {}\n", date_part(declined_at)));
        push_note(&mut out, document.decline_note.as_deref().unwrap_or(""));
    }
    out.push('\n');
    for record in &record.versions {
        let version = &record.version;
        let state = match &version.sent_at {
            Some(sent_at) => format!("sent {}", date_part(sent_at)),
            None => "draft".to_string(),
        };
        out.push_str(&format!(
            "Version {}  {}  {state}\n",
            version.number, version.checksum
        ));
        if let Some(executed) = &version.executed_checksum {
            out.push_str(&format!(
                "  executed copy  {executed}  (the signed PDF with its signing record appended)\n"
            ));
        }
        if file_missing(version) {
            out.push_str(&format!(
                "  PDF MISSING: {} is not on disk; restore it from a backup that includes the documents folder\n",
                version.file_path
            ));
        }
        for recipient in record.recipients.iter().chain(&record.ccs) {
            out.push_str(&format!(
                "  {:<12}  {} <{}>\n",
                recipient.role.as_str(),
                printable(&recipient.name),
                printable(&recipient.email)
            ));
        }
        if let Some(greeting) = &version.email_greeting {
            out.push_str("  email greeting:\n");
            for line in greeting.lines() {
                out.push_str(&format!("    {}\n", printable(line)));
            }
        }
        for signature in &record.signatures {
            let verb = match signature.role {
                SignatureRole::Client => "accepted",
                SignatureRole::Countersign => "countersigned",
            };
            let title = signature
                .title
                .as_deref()
                .map(|t| format!(", {}", printable(t)))
                .unwrap_or_default();
            out.push_str(&format!(
                "  {verb} by {}{title} ({}) at {}",
                printable(&signature.name),
                signature.method.as_str(),
                signature.signed_at
            ));
            if let Some(typed) = &signature.typed_name {
                out.push_str(&format!(", typed \"{}\"", printable(typed)));
            }
            out.push_str(&evidence(signature.method, signature.ip.as_deref()));
            out.push('\n');
        }
        for request in &record.change_requests {
            out.push_str(&format!(
                "  changes requested by {} ({}) at {}{}\n",
                printable(&request.name),
                request.method.as_str(),
                request.requested_at,
                evidence(request.method, request.ip.as_deref())
            ));
            push_note(&mut out, &request.note);
        }
        for reminder in &record.reminders {
            out.push_str(&format!(
                "  reminded {} {} <{}> on {}\n",
                reminder.role.as_str(),
                printable(&reminder.name),
                printable(&reminder.email),
                date_part(&reminder.sent_at)
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use nigel_core::documents::model::{
        ChangeRequest, Document, DocumentReminder, DocumentVersion, Method, Recipient, Signature,
        VersionRecord,
    };
    use nigel_core::documents::send::DocumentSendStep;
    use nigel_core::documents::sync::{DocumentSyncFailure, DocumentSyncLine};
    use nigel_core::documents::testing::{
        fixture_pdf, pat, sam, seed_client, seed_document, sent_document_with_fakes, test_conn,
        FakeDocumentPublisher, FakeMailer, FakeResponseSource,
    };

    #[test]
    fn the_sync_report_prints_one_line_per_document() {
        let report = DocumentSyncReport {
            documents_checked: 2,
            recorded: 1,
            lines: vec![DocumentSyncLine {
                document_id: 3,
                title: "Website rebuild".into(),
                recorded: vec!["Pat Example accepted version 2".into()],
                refused: vec!["a response for version 1 does not match version 2".into()],
                warnings: vec![],
                status: DocumentStatus::Accepted,
            }],
            failures: vec![DocumentSyncFailure {
                document_id: 4,
                message: "r2 403: denied".into(),
            }],
        };
        let out = format_sync_report(&report);
        assert!(out.contains("#3 Website rebuild: Pat Example accepted version 2 → accepted"));
        assert!(out.contains("  refused: a response for version 1"));
        assert!(out.contains("Recorded 1 new response(s)"));
        assert!(!out.contains("sync failed"), "{out}");
        assert_eq!(
            format_sync_failures(&report),
            vec!["notice: document sync failed for #4: r2 403: denied".to_string()]
        );
    }

    #[test]
    fn the_launch_sync_surfaces_refused_responses_as_notices() {
        let report = DocumentSyncReport {
            documents_checked: 2,
            recorded: 1,
            lines: vec![DocumentSyncLine {
                document_id: 3,
                title: "Website rebuild".into(),
                recorded: vec!["Pat Example accepted version 2".into()],
                refused: vec!["Sam\x1b[2J Example's response was not recorded: it names a different recipient.".into()],
                warnings: vec!["republish failed".into()],
                status: DocumentStatus::Accepted,
            }],
            failures: vec![DocumentSyncFailure {
                document_id: 4,
                message: "r2 403: denied".into(),
            }],
        };
        assert_eq!(
            format_launch_sync_notices(&report),
            vec![
                "notice: document sync failed for #4: r2 403: denied".to_string(),
                "notice: document #3: Sam [2J Example's response was not recorded: it names a different recipient.".to_string(),
                "notice: republish failed".to_string(),
                "notice: recorded 1 new document response(s)".to_string(),
            ]
        );
    }

    #[test]
    fn a_checked_document_with_nothing_new_says_so() {
        let report = DocumentSyncReport {
            documents_checked: 1,
            recorded: 0,
            lines: vec![DocumentSyncLine {
                document_id: 1,
                title: "Website rebuild".into(),
                recorded: vec![],
                refused: vec![],
                warnings: vec![],
                status: DocumentStatus::Sent,
            }],
            failures: vec![],
        };
        assert_eq!(
            format_sync_report(&report),
            "#1 Website rebuild: no new responses (sent)\nRecorded 0 new response(s)"
        );
    }

    #[test]
    fn the_sync_report_strips_control_characters_from_recipient_text() {
        let report = DocumentSyncReport {
            documents_checked: 1,
            recorded: 1,
            lines: vec![DocumentSyncLine {
                document_id: 3,
                title: "Website rebuild".into(),
                recorded: vec!["Pat\x1b[2J Example accepted version 2".into()],
                refused: vec!["bad\x07 name".into()],
                warnings: vec!["warn\x1b[0m".into()],
                status: DocumentStatus::Accepted,
            }],
            failures: vec![],
        };
        let out = format_sync_report(&report);
        assert!(!out.contains('\x1b') && !out.contains('\x07'), "{out:?}");
        assert!(out.contains("Pat [2J Example"));
        assert_eq!(printable("a\nb\tc\x00"), "a\nb c ");
    }

    #[test]
    fn sync_with_records_an_online_accept() {
        let (dir, conn) = test_conn();
        let (id, p, src) = sent_document_with_fakes(&conn, dir.path());
        let doc = get_document(&conn, id).unwrap();
        let v = latest_version(&conn, id).unwrap();
        let signer = nigel_core::documents::store::recipients(&conn, v.id)
            .unwrap()
            .remove(0);
        src.put_response(
            &doc.token,
            1,
            &signer.token,
            nigel_core::documents::wire::DocumentResponse {
                action: nigel_core::documents::wire::ResponseAction::Accept,
                version: 1,
                checksum: v.checksum.clone(),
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
        assert!(sync_with(&conn, "Initech", &src, Some(&p))
            .unwrap()
            .contains("→ accepted"));
    }

    #[test]
    fn remind_with_prints_each_person_reminded_and_show_lists_them() {
        let _config = nigel_core::settings::TempConfigDir::new();
        let (dir, conn) = test_conn();
        let (id, _, _) = sent_document_with_fakes(&conn, dir.path());
        let ctx = ReminderContext {
            company: "Initech",
            documents_base: FakeDocumentPublisher::BASE,
            today: "2026-10-12",
            greeting: None,
        };
        let mailer = FakeMailer::default();
        let out = remind_with(&conn, id, &ctx, &mailer).unwrap();
        assert!(
            out.starts_with(&format!("Reminded about document #{id} v1:")),
            "{out}"
        );
        assert_eq!(out.matches("/index.html").count(), 2);
        assert_eq!(mailer.sent.borrow().len(), 2);
        let shown = format_document_show(&document_record(&conn, id).unwrap(), |_| false);
        assert!(shown.contains("reminded signer Pat Example <pat@cedar.test> on 2026-10-12"));
        assert!(shown.contains("reminded collaborator Sam Example <sam@cedar.test> on 2026-10-12"));
    }

    #[test]
    fn the_remind_summary_says_nothing_is_republished() {
        assert_eq!(
            format_remind_summary("Website rebuild", 1, "2026-10-05", 2),
            "Document: Website rebuild, version 1, sent 2026-10-05\nThis emails the 2 people above the link they were already sent. Nothing is republished and the pages stay as they are."
        );
    }

    #[test]
    fn send_with_prints_each_recipients_link() {
        let _config = nigel_core::settings::TempConfigDir::new();
        let (dir, conn) = test_conn();
        let id = seed_document(
            &conn,
            dir.path(),
            seed_client(&conn, "Cedar Systems"),
            "Website rebuild",
        );
        let ctx = SendContext {
            data_dir: dir.path(),
            company: "Initech",
            response_url: None,
            today: "2026-10-05",
            greeting: None,
            expected_checksum: None,
        };
        let (p, m, s) = (
            FakeDocumentPublisher::default(),
            FakeMailer::default(),
            FakeResponseSource::default(),
        );
        let out = send_with(&conn, id, &[pat(), sam()], &ctx, &p, &m, &s).unwrap();
        assert!(out.starts_with("Sent document #1 v1:"));
        assert_eq!(out.matches("/index.html").count(), 2);
        assert!(out.contains("signer") && out.contains("collaborator"));
    }

    #[test]
    fn revise_with_and_withdraw_with_report_and_surface_warnings() {
        let (dir, conn) = test_conn();
        let (id, p, s) = sent_document_with_fakes(&conn, dir.path());
        let (msg, warnings) = revise_with(
            &conn,
            dir.path(),
            id,
            &fixture_pdf("v2"),
            "2026-10-06",
            "Initech",
            Some(&p),
            Some(&s),
        )
        .unwrap();
        assert_eq!(
            msg,
            format!("Revised document #{id}: version 2 is a draft.")
        );
        assert!(warnings.is_empty());
        let no_email = crate::cli::CancelArgs {
            no_email: true,
            skip_response_check: true,
            ..crate::cli::CancelArgs::default()
        };
        let plan = plan_withdraw::<FakeResponseSource, FakeDocumentPublisher>(
            &conn, id, "Initech", &no_email, None, None,
        )
        .unwrap();
        let mailer = FakeMailer::default();
        let (msg, warnings, emails) =
            withdraw_with::<FakeDocumentPublisher, FakeResponseSource, FakeMailer>(
                &conn,
                id,
                "2026-10-07",
                "Initech",
                &plan,
                None,
                None,
                Ok(&mailer),
            )
            .unwrap();
        assert_eq!(msg, format!("Withdrew document #{id}."));
        assert_eq!(warnings.len(), 2);
        assert_eq!(emails.lines(), ["No email was sent, as asked."]);
        assert!(mailer.sent.borrow().is_empty(), "--no-email emails nobody");
    }

    /// Plan and carry out a withdrawal of `id` with `args`, against fakes.
    fn withdraw_through_the_cli(
        conn: &Connection,
        id: i64,
        args: &crate::cli::CancelArgs,
        mailer: &FakeMailer,
    ) -> CancellationEmails {
        let source = FakeResponseSource::default();
        let publisher = FakeDocumentPublisher::default();
        let plan =
            plan_withdraw(conn, id, "Initech", args, Some(&source), Some(&publisher)).unwrap();
        withdraw_with(
            conn,
            id,
            "2026-10-07",
            "Initech",
            &plan,
            Some(&publisher),
            Some(&source),
            Ok(mailer),
        )
        .unwrap()
        .2
    }

    #[test]
    fn withdraw_carries_the_note_and_the_message_into_every_email() {
        let (dir, conn) = test_conn();
        let id = sent_with_a_cc(&conn, dir.path());
        let mailer = FakeMailer::default();
        let emails = withdraw_through_the_cli(
            &conn,
            id,
            &crate::cli::CancelArgs {
                message: Some("Dear ${fullName},".into()),
                note: Some("A corrected version will follow.".into()),
                ..crate::cli::CancelArgs::default()
            },
            &mailer,
        );
        let sent = mailer.sent.borrow();
        assert_eq!(emails.emailed.len(), sent.len());
        assert!(
            sent[0].text.starts_with("Dear Pat Example,"),
            "{}",
            sent[0].text
        );
        for mail in sent.iter() {
            assert!(
                mail.text.contains("\n\nA corrected version will follow.\n"),
                "{}",
                mail.text
            );
        }
    }

    #[test]
    fn withdraw_with_no_message_opens_with_no_greeting() {
        let (dir, conn) = test_conn();
        let (id, ..) = sent_document_with_fakes(&conn, dir.path());
        let mailer = FakeMailer::default();
        withdraw_through_the_cli(
            &conn,
            id,
            &crate::cli::CancelArgs {
                message: crate::cli::greeting_arg(None, true),
                ..crate::cli::CancelArgs::default()
            },
            &mailer,
        );
        let sent = mailer.sent.borrow();
        assert!(
            sent[0].text.starts_with("Initech has withdrawn"),
            "{}",
            sent[0].text
        );
    }

    #[test]
    fn withdraw_refuses_when_the_people_changed_after_the_prompt() {
        let (dir, conn) = test_conn();
        let (id, publisher, source) = sent_document_with_fakes(&conn, dir.path());
        let args = crate::cli::CancelArgs::default();
        let plan =
            plan_withdraw(&conn, id, "Initech", &args, Some(&source), Some(&publisher)).unwrap();
        nigel_core::documents::record::add_version(
            &conn,
            dir.path(),
            id,
            &fixture_pdf("v2"),
            "2026-10-08",
        )
        .unwrap();
        let lee = nigel_core::documents::model::NewRecipient {
            role: nigel_core::documents::model::RecipientRole::Signer,
            name: "Lee Example".into(),
            email: "lee@cedar.test".into(),
        };
        nigel_core::documents::send::send_document(
            &conn,
            id,
            &[lee],
            &nigel_core::documents::send::SendContext {
                data_dir: dir.path(),
                company: "Initech",
                response_url: None,
                today: "2026-10-08",
                greeting: None,
                expected_checksum: None,
            },
            &publisher,
            &FakeMailer::default(),
            &source,
        )
        .unwrap();
        let mailer = FakeMailer::default();
        let Err(err) = withdraw_with(
            &conn,
            id,
            "2026-10-09",
            "Initech",
            &plan,
            Some(&publisher),
            Some(&source),
            Ok(&mailer),
        ) else {
            panic!("refused")
        };
        assert!(err.to_string().contains("lee@cedar.test"), "{err}");
        assert!(mailer.sent.borrow().is_empty());
    }

    #[test]
    fn a_change_request_the_checks_record_is_said_when_it_is_found() {
        use nigel_core::documents::wire::ResponseAction;
        for before_the_prompt in [true, false] {
            let (dir, conn) = test_conn();
            let (id, publisher, source) = sent_document_with_fakes(&conn, dir.path());
            let request_changes = || {
                nigel_core::documents::testing::respond_online(
                    &conn,
                    &source,
                    id,
                    0,
                    ResponseAction::RequestChanges,
                    "2026-10-06T10:00:00Z",
                )
            };
            if before_the_prompt {
                request_changes();
            }
            let plan = plan_withdraw(
                &conn,
                id,
                "Initech",
                &crate::cli::CancelArgs::default(),
                Some(&source),
                Some(&publisher),
            )
            .unwrap();
            if !before_the_prompt {
                request_changes();
            }
            let (_, warnings, _) = withdraw_with(
                &conn,
                id,
                "2026-10-07",
                "Initech",
                &plan,
                Some(&publisher),
                Some(&source),
                Ok(&FakeMailer::default()),
            )
            .unwrap();
            let said = |lines: &[String]| {
                lines
                    .iter()
                    .filter(|w| w.starts_with("Recorded while checking the responses: Pat Example"))
                    .count()
            };
            let shown = plan.confirmation(&conn, &crate::cli::CancelArgs::default());
            assert_eq!(
                (said(&shown), said(&warnings)),
                match before_the_prompt {
                    true => (1, 0),
                    false => (0, 1),
                },
                "{before_the_prompt}: {shown:?} {warnings:?}"
            );
        }
    }

    #[test]
    fn a_signature_that_arrives_while_the_prompt_waits_refuses_the_withdrawal() {
        let (dir, conn) = test_conn();
        let (id, publisher, source) = sent_document_with_fakes(&conn, dir.path());
        let plan = plan_withdraw(
            &conn,
            id,
            "Initech",
            &crate::cli::CancelArgs::default(),
            Some(&source),
            Some(&publisher),
        )
        .unwrap();
        let document = get_document(&conn, id).unwrap();
        let version = nigel_core::documents::store::latest_sent_version(&conn, id)
            .unwrap()
            .unwrap();
        let signer = nigel_core::documents::store::recipients(&conn, version.id)
            .unwrap()
            .remove(0);
        source.put_response(
            &document.token,
            1,
            &signer.token,
            nigel_core::documents::wire::DocumentResponse {
                action: nigel_core::documents::wire::ResponseAction::Accept,
                version: 1,
                checksum: version.checksum.clone(),
                recipient_token: signer.token.clone(),
                typed_name: Some("Pat Example".into()),
                title: None,
                consent: Some(true),
                note: None,
                received_at: "2026-10-06T10:05:00Z".into(),
                ip: None,
                user_agent: None,
            },
        );
        let mailer = FakeMailer::default();
        let Err(err) = withdraw_with(
            &conn,
            id,
            "2026-10-07",
            "Initech",
            &plan,
            Some(&publisher),
            Some(&source),
            Ok(&mailer),
        ) else {
            panic!("refused")
        };
        assert!(err.to_string().contains("countersign"), "{err}");
        assert!(mailer.sent.borrow().is_empty());
    }

    #[test]
    fn withdraw_refuses_unchecked_responses_unless_told_to_go_ahead() {
        let (dir, conn) = test_conn();
        let (id, publisher, _) = sent_document_with_fakes(&conn, dir.path());
        let down = FakeResponseSource {
            fail_fetch: true,
            ..FakeResponseSource::default()
        };
        let Err(err) = plan_withdraw(
            &conn,
            id,
            "Initech",
            &crate::cli::CancelArgs::default(),
            Some(&down),
            Some(&publisher),
        ) else {
            panic!("refused")
        };
        assert!(err.to_string().contains("--skip-response-check"), "{err}");

        let args = crate::cli::CancelArgs {
            skip_response_check: true,
            ..crate::cli::CancelArgs::default()
        };
        let plan =
            plan_withdraw(&conn, id, "Initech", &args, Some(&down), Some(&publisher)).unwrap();
        assert!(plan
            .confirmation(&conn, &args)
            .iter()
            .any(|line| line.contains("could not be checked")));
        let mailer = FakeMailer::default();
        withdraw_with(
            &conn,
            id,
            "2026-10-07",
            "Initech",
            &plan,
            Some(&publisher),
            Some(&down),
            Ok(&mailer),
        )
        .unwrap();
        assert!(mailer.sent.borrow()[0]
            .text
            .contains(nigel_core::invoicing::client_emails::RESPONSES_UNCHECKED_LINE));
    }

    #[test]
    fn replace_with_reports_the_version_and_its_new_checksum() {
        let (dir, conn) = test_conn();
        let client = seed_client(&conn, "Cedar Systems");
        let id = seed_document(&conn, dir.path(), client, "Website rebuild");
        let pdf = fixture_pdf("corrected");
        let msg = replace_with(&conn, dir.path(), id, &pdf, "2026-10-06").unwrap();
        assert_eq!(
            msg,
            format!(
                "Replaced the PDF of document #{id}: Website rebuild (version 1, draft, {})",
                nigel_core::documents::model::checksum_of(&pdf)
            )
        );
    }

    #[test]
    fn recipients_default_to_the_billing_contact_and_take_collaborators() {
        let (_dir, conn) = test_conn();
        let client = seed_client(&conn, "Cedar Systems");
        assert_eq!(
            resolve_recipients(
                &conn,
                0,
                client,
                None,
                &["Sam Example <sam@cedar.test>".into()],
                Some(&[]),
            )
            .unwrap()
            .0,
            vec![pat(), sam()]
        );
        let lee = resolve_recipients(
            &conn,
            0,
            client,
            Some("Lee Example <lee@cedar.test>"),
            &[],
            Some(&[]),
        )
        .unwrap()
        .0;
        assert_eq!(
            (lee.len(), lee[0].name.as_str(), lee[0].role),
            (1, "Lee Example", RecipientRole::Signer)
        );
    }

    /// A document sent to Pat with Alex copied, by the CLI's own send.
    fn sent_with_a_cc(conn: &Connection, dir: &std::path::Path) -> i64 {
        let id = seed_document(
            conn,
            dir,
            seed_client(conn, "Cedar Systems"),
            "Website rebuild",
        );
        let (recipients, _) = resolve_recipients(
            conn,
            id,
            1,
            None,
            &[],
            Some(&["Alex Example <alex@cedar.test>".into()]),
        )
        .unwrap();
        let ctx = SendContext {
            data_dir: dir,
            company: "Initech",
            response_url: Some("https://docs.example.test/d/respond"),
            today: "2026-10-05",
            greeting: None,
            expected_checksum: None,
        };
        send_with(
            conn,
            id,
            &recipients,
            &ctx,
            &FakeDocumentPublisher::default(),
            &FakeMailer::default(),
            &FakeResponseSource::default(),
        )
        .unwrap();
        id
    }

    #[test]
    fn the_cli_carries_ccs_over_unless_told_otherwise() {
        let (dir, conn) = test_conn();
        let id = sent_with_a_cc(&conn, dir.path());
        let (carried, notes) = resolve_recipients(&conn, id, 1, None, &[], None).unwrap();
        assert!(notes.is_empty());
        assert_eq!(
            carried
                .iter()
                .map(|r| (r.role, r.email.as_str()))
                .collect::<Vec<_>>(),
            [
                (RecipientRole::Signer, "pat@cedar.test"),
                (RecipientRole::Cc, "alex@cedar.test")
            ]
        );
        let (none, _) = resolve_recipients(&conn, id, 1, None, &[], Some(&[])).unwrap();
        assert_eq!(none.len(), 1, "--no-cc copies nobody");
        let (named, _) =
            resolve_recipients(&conn, id, 1, None, &[], Some(&["lee@cedar.test".into()])).unwrap();
        assert_eq!(
            named[1].email, "lee@cedar.test",
            "--cc replaces the carried CCs"
        );

        let (as_signer, notes) = resolve_recipients(
            &conn,
            id,
            1,
            Some("Alex Example <alex@cedar.test>"),
            &[],
            None,
        )
        .unwrap();
        assert_eq!(as_signer.len(), 1, "the new signer is not copied as well");
        assert_eq!(notes.len(), 1);
    }

    #[test]
    fn decline_and_withdraw_from_the_cli_email_the_ccs() {
        let (dir, conn) = test_conn();
        let id = sent_with_a_cc(&conn, dir.path());
        let mailer = FakeMailer::default();
        let warnings = decline_with::<FakeDocumentPublisher, FakeResponseSource, _>(
            &conn,
            id,
            Some("Not this quarter"),
            "2026-10-06",
            "Initech",
            None,
            None,
            Ok(&mailer),
        )
        .unwrap();
        assert!(
            !warnings.iter().any(|w| w.contains("alex@")),
            "{warnings:?}"
        );
        {
            let sent = mailer.sent.borrow();
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].to, "Alex Example <alex@cedar.test>");
            assert!(sent[0].subject.contains("Declined"), "{}", sent[0].subject);
        }

        let (dir, conn) = test_conn();
        let id = sent_with_a_cc(&conn, dir.path());
        let mailer = FakeMailer::default();
        let emails =
            withdraw_through_the_cli(&conn, id, &crate::cli::CancelArgs::default(), &mailer);
        let sent = mailer.sent.borrow();
        let to: Vec<&str> = sent.iter().map(|m| m.to.as_str()).collect();
        assert_eq!(to.last(), Some(&"Alex Example <alex@cedar.test>"), "{to:?}");
        assert!(to.len() > 1, "the signer is emailed too: {to:?}");
        assert_eq!(emails.emailed.len(), to.len());
        for mail in sent.iter() {
            assert!(mail.subject.contains("Withdrawn"), "{}", mail.subject);
        }
    }

    #[test]
    fn the_summary_says_what_sending_will_do() {
        let out = format_send_summary(
            "Website rebuild",
            "Cedar Systems",
            1,
            &[pat(), sam()],
            Some("docs.example.test"),
            false,
        );
        assert!(out.contains("Pat Example <pat@cedar.test> (signer)"));
        assert!(out.contains("docs.example.test"));
        assert!(out.contains("no response form"));
    }

    #[test]
    fn the_summary_says_only_the_signer_can_accept() {
        let out = format_send_summary(
            "Website rebuild",
            "Cedar Systems",
            1,
            &[pat(), sam()],
            None,
            true,
        );
        assert!(
            out.contains(
                "The signer can accept or request changes on their page; collaborators can request changes."
            ),
            "{out}"
        );
        assert!(!out.contains("Recipients can accept"), "{out}");
        let alone =
            format_send_summary("Website rebuild", "Cedar Systems", 1, &[pat()], None, true);
        assert!(
            alone.contains("The signer can accept or request changes on their page. This"),
            "{alone}"
        );
    }

    #[test]
    fn the_summary_names_the_documents_host_not_the_invoice_host() {
        let mut config = nigel_core::settings::DocumentsConfig::default();
        config.invoicing.public_base_url = Some("https://billing.example.test/i".into());
        assert_eq!(
            send_publish_host(&config).as_deref(),
            Some("billing.example.test")
        );
        config.documents_base_url = Some("https://docs.example.test/d".into());
        assert_eq!(
            send_publish_host(&config).as_deref(),
            Some("docs.example.test")
        );
        config.invoicing.public_base_url = None;
        assert_eq!(
            send_publish_host(&config).as_deref(),
            Some("docs.example.test")
        );
    }

    #[test]
    fn a_failure_after_emailing_names_who_was_emailed_and_that_their_links_are_dead() {
        let failure = DocumentSendFailure {
            step: DocumentSendStep::Record,
            completed: vec![],
            emailed: vec!["pat@cedar.test".into(), "sam@cedar.test".into()],
            document_status: None,
            cleanup_warnings: vec!["Warning: manifest not closed.".into()],
            source: NigelError::Other("disk full".into()),
        };
        let out = format_send_failure(&failure);
        assert!(out.contains("record step"));
        assert!(out.contains("pat@cedar.test, sam@cedar.test"));
        assert!(out.contains("no longer live"));
        assert!(out.contains("Warning: manifest not closed."));
    }

    #[test]
    fn a_failure_before_any_email_does_not_mention_emails() {
        let failure = DocumentSendFailure {
            step: DocumentSendStep::Publish,
            completed: vec![],
            emailed: vec![],
            document_status: None,
            cleanup_warnings: vec![],
            source: NigelError::Other("boom".into()),
        };
        assert!(!format_send_failure(&failure).contains("emailed"));
    }

    #[test]
    fn the_kind_list_marks_inactive_rows() {
        let kinds = vec![
            DocumentKind {
                id: 1,
                name: "Proposal".into(),
                active: true,
                position: 0,
            },
            DocumentKind {
                id: 4,
                name: "SOW".into(),
                active: false,
                position: 3,
            },
        ];
        let out = format_kind_list(&kinds);
        assert!(out.contains("Proposal") && out.contains("SOW") && out.contains("inactive"));
    }

    fn fixture_record() -> DocumentRecord {
        let version =
            |id: i64, number: i64, checksum: &str, sent_at: Option<&str>| DocumentVersion {
                id,
                document_id: 1,
                number,
                file_path: format!("documents/1/v{number}.pdf"),
                checksum: checksum.into(),
                sent_at: sent_at.map(Into::into),
                created_at: "2026-10-05T09:00:00Z".into(),
                client_name: None,
                executed_checksum: None,
                executed_public_checksum: None,
                email_greeting: None,
            };
        let recipient = |id: i64, role: RecipientRole, name: &str, email: &str| Recipient {
            id,
            version_id: 1,
            role,
            name: name.into(),
            email: email.into(),
            token: "t".into(),
            position: id,
        };
        DocumentRecord {
            document: Document {
                id: 1,
                client_id: 1,
                kind_id: 1,
                kind: "Proposal".into(),
                title: "Website rebuild".into(),
                token: "tok".into(),
                declined_at: None,
                decline_note: None,
                withdrawn_at: None,
                created_at: "2026-10-05T09:00:00Z".into(),
                updated_at: "2026-10-05T17:04:11Z".into(),
                status: DocumentStatus::ChangesRequested,
            },
            client_name: "Cedar Systems".into(),
            versions: vec![
                VersionRecord {
                    version: version(1, 1, "sha256:aa", Some("2026-10-05")),
                    recipients: vec![
                        recipient(1, RecipientRole::Signer, "Pat Example", "pat@cedar.test"),
                        recipient(
                            2,
                            RecipientRole::Collaborator,
                            "Sam Example",
                            "sam@cedar.test",
                        ),
                    ],
                    ccs: vec![],
                    signatures: vec![],
                    change_requests: vec![ChangeRequest {
                        id: 1,
                        version_id: 1,
                        recipient_id: Some(2),
                        name: "Sam Example".into(),
                        email: Some("sam@cedar.test".into()),
                        method: Method::Online,
                        requested_at: "2026-10-05T17:04:11Z".into(),
                        note: "Fix the dates".into(),
                        ip: Some("203.0.113.7".into()),
                        user_agent: None,
                        checksum: "sha256:cc".into(),
                    }],
                    reminders: vec![DocumentReminder {
                        id: 1,
                        version_id: 1,
                        role: RecipientRole::Signer,
                        name: "Pat Example".into(),
                        email: "pat@cedar.test".into(),
                        sent_at: "2026-10-04".into(),
                    }],
                },
                VersionRecord {
                    version: version(2, 2, "sha256:bb", None),
                    recipients: vec![],
                    ccs: vec![],
                    signatures: vec![],
                    change_requests: vec![],
                    reminders: vec![],
                },
            ],
        }
    }

    fn signature(role: SignatureRole, method: Method) -> Signature {
        Signature {
            id: 1,
            version_id: 1,
            recipient_id: None,
            role,
            name: "Pat Example".into(),
            email: None,
            method,
            signed_at: "2026-10-06T10:00:00Z".into(),
            typed_name: (method == Method::Online).then(|| "Pat E.".into()),
            title: None,
            ip: (method == Method::Online).then(|| "203.0.113.9".into()),
            user_agent: None,
            checksum: "sha256:dd".into(),
        }
    }

    #[test]
    fn show_prints_an_executed_copy_checksum_beside_its_version() {
        let mut record = fixture_record();
        record.versions[0].version.executed_checksum = Some("sha256:ee".into());
        let out = format_document_show(&record, |_| false);
        assert!(out.contains(
            "  executed copy  sha256:ee  (the signed PDF with its signing record appended)\n"
        ));
    }

    #[test]
    fn show_prints_every_version_with_its_checksum_recipients_and_responses() {
        let out = format_document_show(&fixture_record(), |_| false);
        assert!(out.contains("Document #1  [changes_requested]  Proposal"));
        assert!(out.contains("Client:   Cedar Systems"));
        assert!(out.contains("Version 1  sha256:aa  sent 2026-10-05"));
        assert!(out.contains("signer        Pat Example <pat@cedar.test>"));
        assert!(out.contains("collaborator  Sam Example <sam@cedar.test>"));
        assert!(out.contains(
            "changes requested by Sam Example (online) at 2026-10-05T17:04:11Z, ip 203.0.113.7"
        ));
        assert!(out.contains("    | Fix the dates"));
        assert!(out.contains("reminded signer Pat Example <pat@cedar.test> on 2026-10-04"));
        assert!(out.contains("Version 2  sha256:bb  draft"));
    }

    #[test]
    fn show_prints_the_greeting_a_version_was_sent_with() {
        let mut record = fixture_record();
        record.versions[0].version.email_greeting =
            Some("Thanks for the call.\nThe SOW is attached.".into());
        let out = format_document_show(&record, |_| false);
        assert!(
            out.contains("  email greeting:\n    Thanks for the call.\n    The SOW is attached.\n"),
            "{out}"
        );
        let (_, v2) = out.split_once("Version 2").unwrap();
        assert!(!v2.contains("email greeting"), "{out}");
        assert!(!format_document_show(&fixture_record(), |_| false).contains("email greeting"));
    }

    #[test]
    fn show_flags_a_version_whose_pdf_is_missing() {
        let out = format_document_show(&fixture_record(), |v| v.number == 2);
        let (v1, v2) = out.split_once("Version 2").unwrap();
        assert!(!v1.contains("PDF MISSING"));
        assert!(v2.contains("PDF MISSING: documents/1/v2.pdf is not on disk"));
    }

    #[test]
    fn a_note_prints_as_its_own_text() {
        let mut record = fixture_record();
        record.versions[0].change_requests[0].note = "<b>x</b>\nsecond line".into();
        let out = format_document_show(&record, |_| false);
        assert!(out.contains("    | <b>x</b>\n    | second line"));
    }

    #[test]
    fn signatures_print_their_method_and_online_evidence() {
        let mut record = fixture_record();
        record.versions[0].signatures = vec![
            signature(SignatureRole::Client, Method::Online),
            signature(SignatureRole::Countersign, Method::Manual),
        ];
        let out = format_document_show(&record, |_| false);
        assert!(out.contains(
            "accepted by Pat Example (online) at 2026-10-06T10:00:00Z, typed \"Pat E.\", ip 203.0.113.9"
        ));
        assert!(out.contains("countersigned by Pat Example (manual) at 2026-10-06T10:00:00Z\n"));
    }

    #[test]
    fn show_passes_recipient_supplied_text_through_printable() {
        let mut record = fixture_record();
        record.versions[0].change_requests[0].note =
            "Fix\x1b[2J the dates\roverwritten\nsee \u{202E}txt.exe".into();
        let mut accepted = signature(SignatureRole::Client, Method::Online);
        accepted.typed_name = Some("Pat\u{2066} E.\x07".into());
        record.versions[0].signatures = vec![accepted];
        let out = format_document_show(&record, |_| false);
        assert!(
            !out.contains(['\x1b', '\r', '\x07', '\u{202E}', '\u{2066}']),
            "{out:?}"
        );
        assert!(out.contains("    | Fix [2J the dates overwritten\n    | see  txt.exe\n"));
        assert!(out.contains("typed \"Pat  E. \""));
    }

    #[test]
    fn printable_maps_carriage_returns_and_bidi_controls() {
        assert_eq!(printable("a\r\nb"), "a \nb");
        assert_eq!(
            printable("\u{061C}\u{200E}\u{200F}\u{202A}\u{202B}\u{202C}\u{202D}\u{202E}\u{2066}\u{2067}\u{2068}\u{2069}x"),
            "            x"
        );
        assert_eq!(printable("Café — naïve"), "Café — naïve");
    }

    #[test]
    fn a_decline_prints_its_date_and_note() {
        let mut record = fixture_record();
        record.document.declined_at = Some("2026-10-07".into());
        record.document.decline_note = Some("Out of budget".into());
        let out = format_document_show(&record, |_| false);
        assert!(out.contains("Declined: 2026-10-07\n    | Out of budget"));
    }

    #[test]
    fn the_list_shows_status_kind_client_and_version() {
        let rows = vec![DocumentListRow {
            id: 1,
            title: "Website rebuild".into(),
            kind: "Proposal".into(),
            client_id: 1,
            client_name: Some("Cedar Systems".into()),
            status: DocumentStatus::Sent,
            latest_version: 2,
            sent_at: Some("2026-10-05".into()),
            updated_at: "2026-10-05".into(),
        }];
        let out = format_document_list(&rows);
        for needle in ["Website rebuild", "Proposal", "Cedar Systems", "sent", "v2"] {
            assert!(out.contains(needle), "{needle}");
        }
    }

    #[test]
    fn an_unknown_status_names_the_valid_ones() {
        let err = parse_status("bogus").unwrap_err().to_string();
        assert!(err.contains(
            "Unknown status: bogus. Use one of: draft, sent, changes_requested, accepted, declined, executed, withdrawn."
        ));
    }

    #[test]
    fn signing_record_says_published_only_when_it_was_and_fails_when_r2_was_set() {
        use nigel_core::invoicing::gateway::{Unavailable, UnavailableState};
        let record = |published: bool, state: Option<UnavailableState>| RegeneratedRecord {
            path: std::path::PathBuf::from("/data/documents/3/v1-signing-record.pdf"),
            executed_path: None,
            filename: "Website-rebuild-v1-signing-record.pdf".into(),
            published,
            executed_published: false,
            unavailable: state.map(|state| Unavailable {
                service: "R2",
                keys: &["r2_bucket"],
                state,
            }),
            warnings: Vec::new(),
        };

        let (lines, outcome) = report_regenerated(3, &record(true, None));
        assert_eq!(
            lines[1],
            "Published it as Website-rebuild-v1-signing-record.pdf."
        );
        assert!(outcome.is_ok());

        let (lines, outcome) =
            report_regenerated(3, &record(false, Some(UnavailableState::NotConfigured)));
        assert_eq!(
            lines[1],
            "Wrote it locally; R2 is not configured, so it was not published."
        );
        assert!(outcome.is_ok());

        let (lines, outcome) = report_regenerated(3, &record(false, None));
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(outcome.is_err(), "a configured publish that failed");

        let (lines, outcome) = report_regenerated(
            3,
            &record(false, Some(UnavailableState::Partial(vec!["r2_bucket"]))),
        );
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(outcome.is_err(), "a partly configured R2 is an error");

        let copy = |executed_published: bool| RegeneratedRecord {
            executed_path: Some("/data/documents/3/v1-executed.pdf".into()),
            executed_published,
            ..record(true, None)
        };
        let (lines, outcome) = report_regenerated(3, &copy(false));
        assert!(
            !lines
                .iter()
                .any(|l| l.contains("Published the executed copy")),
            "{lines:?}"
        );
        assert_eq!(
            outcome.unwrap_err().to_string(),
            "The executed copy for document #3 was not published."
        );
        let (lines, outcome) = report_regenerated(3, &copy(true));
        assert_eq!(
            lines.last().unwrap(),
            "Published the executed copy beside it."
        );
        assert!(outcome.is_ok());
    }
}
