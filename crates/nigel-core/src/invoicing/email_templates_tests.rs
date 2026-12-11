use super::*;
use crate::invoicing::greeting::GreetingProblem;

fn problem(err: NigelError) -> GreetingProblem {
    match err {
        NigelError::GreetingInvalid(refusal) => refusal.problem,
        other => panic!("not a template refusal: {other:?}"),
    }
}

fn metadata_conn() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE metadata (key TEXT PRIMARY KEY, value TEXT)")
        .unwrap();
    conn
}

#[test]
fn every_default_passes_its_own_checks() {
    for kind in EmailKind::ALL {
        assert_eq!(
            check_template(kind, Part::Subject, kind.default_subject()).unwrap(),
            kind.default_subject(),
            "{kind:?}"
        );
        assert_eq!(
            check_template(kind, Part::Body, kind.default_body()).unwrap(),
            kind.default_body(),
            "{kind:?}"
        );
        assert_eq!(EmailKind::from_key(kind.key()), Some(kind));
        for name in kind.placeholders(Part::Body) {
            assert!(!kind.describe(name).is_empty(), "{kind:?} {name}");
        }
    }
}

#[test]
fn unknown_and_unclosed_placeholders_are_refused() {
    let err =
        check_template(EmailKind::Invoice, Part::Body, "Pay ${payLink} ${frstName}").unwrap_err();
    assert_eq!(
        problem(err),
        GreetingProblem::UnknownPlaceholder("frstName".into())
    );
    let err = check_template(EmailKind::Signed, Part::Body, "Hi ${documentTitle").unwrap_err();
    assert_eq!(problem(err), GreetingProblem::UnclosedPlaceholder);
    let err =
        check_template(EmailKind::Invoice, Part::Body, "${payLink} ${signingLink}").unwrap_err();
    assert_eq!(
        problem(err),
        GreetingProblem::UnknownPlaceholder("signingLink".into()),
        "a document's link is not an invoice's"
    );
}

#[test]
fn the_subject_and_body_have_their_own_length_limits_and_empty_is_refused() {
    let long = format!("${{payLink}}{}", "a".repeat(BODY_MAX_CHARS));
    assert_eq!(
        problem(check_template(EmailKind::Invoice, Part::Body, &long).unwrap_err()),
        GreetingProblem::TemplateTooLong(BODY_MAX_CHARS)
    );
    let at_limit = format!(
        "${{payLink}}{}",
        "a".repeat(BODY_MAX_CHARS - "${payLink}".len())
    );
    assert!(check_template(EmailKind::Invoice, Part::Body, &at_limit).is_ok());
    assert!(
        check_template(EmailKind::Signed, Part::Body, &"a".repeat(5_000)).is_ok(),
        "a document body has room past the greetings' 2,000"
    );
    let subject = "a".repeat(SUBJECT_MAX_CHARS + 1);
    assert_eq!(
        problem(check_template(EmailKind::Invoice, Part::Subject, &subject).unwrap_err()),
        GreetingProblem::TemplateTooLong(SUBJECT_MAX_CHARS)
    );
    assert!(check_template(EmailKind::Invoice, Part::Subject, &subject[1..]).is_ok());
    assert_eq!(
        problem(check_template(EmailKind::Signed, Part::Subject, "  \n ").unwrap_err()),
        GreetingProblem::Empty
    );
}

#[test]
fn a_subject_refuses_a_control_character() {
    for text in [
        "Invoice\t${invoiceNumber}",
        "Invoice\0",
        "Invoice \u{7}bell",
        "Invoice\u{1b}[31m",
    ] {
        assert_eq!(
            problem(check_template(EmailKind::Invoice, Part::Subject, text).unwrap_err()),
            GreetingProblem::ControlCharacter,
            "{text:?}"
        );
    }
    assert!(
        check_template(EmailKind::Invoice, Part::Body, "Pay:\t${payLink}").is_ok(),
        "a body may hold a tab"
    );
}

#[test]
fn a_subject_is_one_line_and_names_no_multi_line_placeholder() {
    for text in [
        "Invoice\n${invoiceNumber}",
        "Invoice\r${invoiceNumber}",
        "Invoice\u{2028}${invoiceNumber}",
    ] {
        assert_eq!(
            problem(check_template(EmailKind::Invoice, Part::Subject, text).unwrap_err()),
            GreetingProblem::LineBreak,
            "{text:?}"
        );
    }
    for name in ["greeting", "signOff", "lineItems", "subject", "ccLine"] {
        let err =
            check_template(EmailKind::Invoice, Part::Subject, &format!("${{{name}}}")).unwrap_err();
        assert!(
            matches!(problem(err), GreetingProblem::UnknownPlaceholder(_)),
            "{name}"
        );
    }
    assert!(check_template(
        EmailKind::Invoice,
        Part::Subject,
        "${companyName} invoice ${invoiceNumber} for ${firstName}"
    )
    .is_ok());
}

#[test]
fn each_link_email_requires_its_link() {
    let cases = [
        (EmailKind::Invoice, "payLink"),
        (EmailKind::Reminder, "payLink"),
        (EmailKind::DocumentSigner, "signingLink"),
        (EmailKind::DocumentCollaborator, "reviewLink"),
        (EmailKind::DocumentCc, "ccLink"),
    ];
    for (kind, link) in cases {
        assert_eq!(kind.required(), &[link]);
        let err = check_template(kind, Part::Body, "Hi ${firstName}").unwrap_err();
        assert_eq!(
            problem(err),
            GreetingProblem::MissingPlaceholder(link.into()),
            "{kind:?}"
        );
        assert!(check_template(kind, Part::Body, &format!("Here: ${{ {link} }}")).is_ok());
    }
    for kind in [
        EmailKind::CcDeclined,
        EmailKind::CcWithdrawn,
        EmailKind::Signed,
    ] {
        assert!(kind.required().is_empty());
        assert!(check_template(kind, Part::Body, "Hi ${firstName}").is_ok());
    }
}

fn values() -> TemplateValues {
    TemplateValues::from_greeting(
        &GreetingValues {
            full_name: "Pat Example".into(),
            client_name: "Cedar Systems".into(),
            company_name: "Initech".into(),
            ..GreetingValues::default()
        },
        None,
        Some("Thanks,\nInitech"),
    )
    .with("notes", "")
    .with("payLink", "https://pay.example/1")
    .with("ccLine", "")
}

#[test]
fn an_empty_paragraph_and_an_empty_line_are_left_out() {
    let body = fill_body(
        EmailKind::Invoice,
        "${greeting}\n\nHi ${firstName},\n\nNotes:\n${notes}\n\n\n\nPay: ${payLink}\n${ccLine}\nBye\n\n${signOff}",
        &values(),
    );
    assert_eq!(
        body,
        "Hi Pat,\n\nPay: https://pay.example/1\nBye\n\nThanks,\nInitech"
    );
}

#[test]
fn a_missing_name_reads_as_the_client() {
    let nameless = TemplateValues::from_greeting(
        &GreetingValues {
            client_name: "Cedar Systems".into(),
            ..GreetingValues::default()
        },
        None,
        None,
    );
    assert_eq!(
        fill_subject("For ${firstName} / ${fullName}", &nameless),
        "For Cedar Systems / Cedar Systems"
    );
}

#[test]
fn a_filled_subject_is_one_line() {
    let v = values().with("notes", "two\nlines");
    assert_eq!(fill_subject("  A ${notes} B ", &v), "A two lines B");
}

#[test]
fn only_a_changed_part_is_saved_and_reset_removes_both() {
    let conn = metadata_conn();
    let kind = EmailKind::Reminder;
    assert_eq!(
        SavedTemplate::load(&conn, kind).unwrap(),
        SavedTemplate::default()
    );
    let saved = save(&conn, kind, kind.default_subject(), "  Pay: ${payLink}  ").unwrap();
    assert_eq!(saved.subject, None, "the default subject is not stored");
    assert_eq!(saved.body.as_deref(), Some("Pay: ${payLink}"));
    assert!(
        crate::db::read_metadata(&conn, &kind.metadata_key(Part::Subject))
            .unwrap()
            .is_none()
    );
    let saved = save(&conn, kind, kind.default_subject(), kind.default_body()).unwrap();
    assert_eq!(saved, SavedTemplate::default(), "saving the default resets");
    save(&conn, kind, "Hello ${firstName}", "Pay: ${payLink}").unwrap();
    assert!(SavedTemplate::load(&conn, kind).unwrap().is_edited());
    assert!(!SavedTemplate::load(&conn, EmailKind::Invoice)
        .unwrap()
        .is_edited());
    reset(&conn, kind).unwrap();
    assert_eq!(
        SavedTemplate::load(&conn, kind).unwrap(),
        SavedTemplate::default()
    );
}

#[test]
fn a_refused_save_writes_nothing_and_a_bad_stored_value_is_refused_on_load() {
    let conn = metadata_conn();
    let kind = EmailKind::DocumentSigner;
    assert!(save(&conn, kind, "Sign ${documentTitle}", "No link here").is_err());
    assert_eq!(
        SavedTemplate::load(&conn, kind).unwrap(),
        SavedTemplate::default()
    );
    crate::db::set_metadata(&conn, &kind.metadata_key(Part::Body), "No link").unwrap();
    let err = SavedTemplate::load(&conn, kind).unwrap_err();
    assert!(
        err.to_string()
            .starts_with("The saved document to the signer email template: "),
        "{err}"
    );
    let (fallback, error) = load_or_built_in(&conn, kind);
    assert_eq!(fallback, SavedTemplate::default());
    assert!(error.is_some());
}

#[test]
fn the_list_shows_every_email_with_its_placeholders() {
    let conn = metadata_conn();
    save(
        &conn,
        EmailKind::Signed,
        "Done: ${documentTitle}",
        EmailKind::Signed.default_body(),
    )
    .unwrap();
    let list = list(&conn).unwrap();
    assert_eq!(list.len(), EmailKind::ALL.len());
    let signed = list.iter().find(|v| v.key == "signed").unwrap();
    assert!(signed.edited);
    assert_eq!(signed.subject, "Done: ${documentTitle}");
    assert_eq!(signed.body, EmailKind::Signed.default_body());
    let invoice = list.iter().find(|v| v.key == "invoice").unwrap();
    assert!(!invoice.edited);
    let pay = invoice
        .placeholders
        .iter()
        .find(|p| p.name == "payLink")
        .unwrap();
    assert!(pay.required && pay.in_subject);
    let items = invoice
        .placeholders
        .iter()
        .find(|p| p.name == "lineItems")
        .unwrap();
    assert!(!items.required && !items.in_subject);
}

#[test]
fn the_operators_own_words_stay_when_their_placeholders_are_empty() {
    let bare = TemplateValues::from_greeting(
        &GreetingValues {
            client_name: "Cedar Systems".into(),
            ..GreetingValues::default()
        },
        None,
        None,
    )
    .with("notes", "")
    .with("payLink", "https://pay.example/1");
    let body = fill_body(
        EmailKind::Invoice,
        "Late fees of 1.5% apply. ${notes}\n\nPay: ${payLink}\n\nKind regards,\n${signOff}",
        &bare,
    );
    assert_eq!(
        body,
        "Late fees of 1.5% apply.\n\nPay: https://pay.example/1\n\nKind regards,"
    );
}

#[test]
fn a_paragraph_of_a_short_label_and_empty_placeholders_is_left_out() {
    let v = values().with("payLink", "").with("terms", "");
    let body = fill_body(
        EmailKind::Invoice,
        "Hi ${firstName},\n\nNotes:\n${notes}\n\nPay now: ${payLink}\n\nTerms: ${terms} ${notes}\n\nThese notes are about the work we did this month:\n${notes}",
        &v,
    );
    assert_eq!(
        body, "Hi Pat,\n\nThese notes are about the work we did this month:",
        "a label is one short line ending in a colon; a longer sentence is the operator's"
    );
}

#[test]
fn a_sentence_ending_in_a_colon_is_the_operators_wording_not_a_label() {
    let bare = TemplateValues::from_greeting(
        &GreetingValues {
            client_name: "Cedar Systems".into(),
            ..GreetingValues::default()
        },
        None,
        None,
    )
    .with("terms", "")
    .with("paymentInstructions", "");
    let cases = [
        (
            "${greeting}\nHere is a summary of your invoice:",
            "Here is a summary of your invoice:",
        ),
        (
            "Late fees apply after 30 days:\n${terms}",
            "Late fees apply after 30 days:",
        ),
        (
            "IMPORTANT: our bank details changed:\n${paymentInstructions}",
            "IMPORTANT: our bank details changed:",
        ),
        ("Notes\u{FF1A}\n${terms}", "Notes\u{FF1A}"),
        ("Notes\n${terms}", "Notes"),
    ];
    for (template, kept) in cases {
        assert_eq!(
            fill_body(EmailKind::Invoice, template, &bare),
            kept,
            "{template}"
        );
    }
}

#[test]
fn a_label_counts_only_when_it_opens_the_paragraph_before_every_placeholder() {
    let v = values().with("terms", "").with("notes", "");
    for template in [
        "Terms:\n${terms}",
        "Payment terms: ${terms}",
        "Notes: ${notes} ${terms}",
    ] {
        assert_eq!(
            fill_body(EmailKind::Invoice, template, &v),
            "",
            "{template}"
        );
    }
    assert_eq!(
        fill_body(EmailKind::Invoice, "${notes}\nTerms:\n${terms}", &v),
        "Terms:",
        "a label after a placeholder is wording"
    );
}

#[test]
fn a_subject_that_fills_to_nothing_gives_way_to_the_built_in_one() {
    let saved = SavedTemplate {
        subject: Some("${dueDate}".into()),
        body: None,
    };
    let v = values().with("dueDate", "");
    assert_eq!(
        saved.subject(&v, || "Built in".into()),
        ("Built in".to_string(), true)
    );
    let v = values().with("dueDate", "2026-12-02");
    assert_eq!(
        saved.subject(&v, || "Built in".into()),
        ("2026-12-02".to_string(), false)
    );
    assert_eq!(
        SavedTemplate::default().subject(&v, || "Built in".into()),
        ("Built in".to_string(), false)
    );
}

#[test]
fn a_broken_saved_template_is_listed_with_its_problem_beside_the_others() {
    let conn = metadata_conn();
    crate::db::set_metadata(
        &conn,
        &EmailKind::Reminder.metadata_key(Part::Body),
        "Please pay ${amountDue}.",
    )
    .unwrap();
    crate::db::set_metadata(
        &conn,
        &EmailKind::Signed.metadata_key(Part::Subject),
        "Signed ${nope}",
    )
    .unwrap();
    let list = list(&conn).expect("one bad template does not fail the list");
    assert_eq!(list.len(), EmailKind::ALL.len());
    let reminder = list.iter().find(|v| v.key == "reminder").unwrap();
    assert!(reminder.edited);
    assert_eq!(reminder.body, "Please pay ${amountDue}.", "shown as saved");
    let problem = reminder.problem.as_deref().unwrap();
    assert!(problem.contains("${payLink}"), "{problem}");
    assert!(problem.contains("no payment reminder is sent"), "{problem}");
    let signed = list.iter().find(|v| v.key == "signed").unwrap();
    assert!(signed
        .problem
        .as_deref()
        .unwrap()
        .contains("built-in wording"));
    assert!(list
        .iter()
        .filter(|v| !matches!(v.key, "reminder" | "signed"))
        .all(|v| v.problem.is_none()));
    let json = serde_json::to_value(reminder).unwrap();
    assert!(json["problem"].is_string());
    let fine = serde_json::to_value(list.iter().find(|v| v.key == "invoice").unwrap()).unwrap();
    assert!(fine.get("problem").is_none());
}

#[test]
fn an_operator_alert_says_what_did_not_go_why_and_where_to_fix_it() {
    let alert = OperatorAlert::template_blocked(
        EmailKind::Reminder,
        "payment reminder(s)",
        &["#1001 for Cedar Systems".into(), "#1002 for Globex".into()],
        "The body must include ${payLink}.",
        "The next run sends them.",
    );
    assert_eq!(
        alert.subject,
        "Nigel: 2 payment reminder(s) not sent; the payment reminder email needs fixing"
    );
    assert!(alert
        .text
        .contains("  - #1001 for Cedar Systems\n  - #1002 for Globex\n"));
    assert!(alert
        .text
        .contains("Why: The body must include ${payLink}."));
    assert!(alert.text.contains("Settings \u{2192} Emails"));
    assert!(alert.text.contains("nigel email show reminder"));
    assert!(alert.text.contains("nigel email reset reminder"));
    assert_eq!(alert.kind, EmailKind::Reminder);
}
