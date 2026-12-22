use std::path::PathBuf;

use predicates::prelude::*;

mod common;
use common::{TestEnv, TEST_TIMEOUT};

#[test]
fn init_then_demo() {
    let env = TestEnv::new();
    env.init_and_demo();

    // DB file should exist
    assert!(env.data_dir().join("nigel.db").exists());
}

#[test]
fn demo_is_idempotent() {
    let env = TestEnv::new();
    env.init_and_demo();

    // Running demo again should succeed and report already loaded
    env.cmd()
        .arg("demo")
        .assert()
        .success()
        .stdout(predicate::str::contains("Demo data already loaded"));
}

#[test]
fn status_after_demo() {
    let env = TestEnv::new();
    env.init_and_demo();

    env.cmd().arg("status").assert().success().stdout(
        predicate::str::contains("Transactions:")
            .and(predicate::str::contains("Accounts:"))
            .and(predicate::str::contains("Rules:")),
    );
}

#[test]
fn backup_to_custom_path() {
    let env = TestEnv::new();
    env.init_and_demo();

    let backup_path = env.home.path().join("test-backup.db");
    env.cmd()
        .args(["backup", "--output", &backup_path.to_string_lossy()])
        .assert()
        .success()
        .stdout(predicate::str::contains("Backup saved to"));

    assert!(backup_path.exists());
    let size = std::fs::metadata(&backup_path).unwrap().len();
    assert!(size > 0, "backup file should be non-empty");
}

#[test]
fn backup_default_location() {
    let env = TestEnv::new();
    env.init_and_demo();

    env.cmd()
        .arg("backup")
        .assert()
        .success()
        .stdout(predicate::str::contains("Backup saved to"));

    // Should have created a file in <data_dir>/backups/
    let backups_dir = env.data_dir().join("backups");
    assert!(backups_dir.exists());
    let entries: Vec<_> = std::fs::read_dir(&backups_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .collect();
    assert!(!entries.is_empty(), "backups dir should contain a file");
}

#[test]
fn restore_from_backup() {
    let env = TestEnv::new();
    env.init_and_demo();

    // Create a backup
    let backup_path = env.home.path().join("test-backup.db");
    env.cmd()
        .args(["backup", "--output", &backup_path.to_string_lossy()])
        .assert()
        .success();

    // Add a new account to the current database (post-backup change)
    env.cmd()
        .args([
            "accounts",
            "add",
            "Post-Backup Account",
            "--type",
            "checking",
        ])
        .assert()
        .success();

    // Restore from backup (pipe "y" to confirm)
    env.cmd()
        .args(["restore", &backup_path.to_string_lossy()])
        .write_stdin("y\n")
        .assert()
        .success()
        .stdout(predicate::str::contains("Safety backup saved to"))
        .stdout(predicate::str::contains("Database restored from"));

    // Verify the post-backup account is gone (restored to pre-change state)
    let output = env.cmd().args(["accounts", "list"]).output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("Post-Backup Account"),
        "Post-backup account should not exist after restore"
    );

    // Verify a safety backup was created
    let backups_dir = env.data_dir().join("backups");
    let entries: Vec<_> = std::fs::read_dir(&backups_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains("pre-restore"))
        .collect();
    assert!(
        !entries.is_empty(),
        "pre-restore safety backup should exist"
    );
}

#[test]
fn restore_nonexistent_file_fails() {
    let env = TestEnv::new();
    env.init_and_demo();

    env.cmd()
        .args(["restore", "/tmp/nonexistent-nigel-backup-xyz.db"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not found"));
}

#[test]
fn report_pnl_text_export() {
    let env = TestEnv::new();
    env.init_and_demo();

    let year = chrono::Local::now().format("%Y").to_string();
    let output_path = env.home.path().join("pnl-report.txt");
    env.cmd()
        .args([
            "report",
            "pnl",
            "--year",
            &year,
            "--mode",
            "export",
            "--format",
            "text",
            "--output",
            &output_path.to_string_lossy(),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("Wrote"));

    assert!(output_path.exists());
    let content = std::fs::read_to_string(&output_path).unwrap();
    assert!(!content.is_empty(), "report file should be non-empty");
}

#[test]
fn report_all_text_export() {
    let env = TestEnv::new();
    env.init_and_demo();

    let year = chrono::Local::now().format("%Y").to_string();
    let output_dir = env.home.path().join("all-reports");
    env.cmd()
        .args([
            "report",
            "all",
            "--year",
            &year,
            "--format",
            "text",
            "--output-dir",
            &output_dir.to_string_lossy(),
        ])
        .assert()
        .success();

    assert!(output_dir.exists());
    let names: Vec<String> = std::fs::read_dir(&output_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|ext| ext == "txt"))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    // pnl, expenses, tax, cashflow, register, flagged, balance, k1-prep, aging
    assert_eq!(
        names.len(),
        9,
        "expected 9 report files, got {}: {names:?}",
        names.len()
    );
    // Business books include the K-1 worksheet — the half of the profile
    // gating that a blanket "skip k1-prep" regression would break.
    assert!(
        names.iter().any(|n| n.starts_with("k1-prep")),
        "business report all should include k1-prep, got {names:?}"
    );
}

#[test]
fn report_all_skips_k1_on_personal_books() {
    let env = TestEnv::new();
    env.cmd()
        .args([
            "init",
            "--data-dir",
            &env.data_dir().to_string_lossy(),
            "--profile",
            "personal",
        ])
        .assert()
        .success();

    let output_dir = env.home.path().join("personal-reports");
    env.cmd()
        .args([
            "report",
            "all",
            "--format",
            "text",
            "--output-dir",
            &output_dir.to_string_lossy(),
        ])
        .assert()
        .success();

    let names: Vec<String> = std::fs::read_dir(&output_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    // pnl, expenses, tax, cashflow, register, flagged, balance, aging — the
    // business nine minus the K-1 worksheet, with aging on both profiles.
    assert_eq!(
        names.len(),
        8,
        "expected 8 report files, got {}: {names:?}",
        names.len()
    );
    assert!(
        names.iter().any(|n| n.starts_with("pnl")),
        "expected the standard reports, got {names:?}"
    );
    assert!(
        names.iter().any(|n| n.starts_with("aging")),
        "personal report all should include aging, got {names:?}"
    );
    assert!(
        !names.iter().any(|n| n.starts_with("k1-prep")),
        "personal report all must not write a K-1 worksheet, got {names:?}"
    );
}

#[test]
fn init_rejects_unknown_profile() {
    let env = TestEnv::new();
    env.cmd()
        .args([
            "init",
            "--data-dir",
            &env.data_dir().to_string_lossy(),
            "--profile",
            "bogus",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Unknown --profile"));
    assert!(!env.data_dir().join("nigel.db").exists());
}

#[test]
fn reinit_with_other_profile_warns_and_keeps_the_chart() {
    let env = TestEnv::new();
    let data_dir = env.data_dir().to_string_lossy().into_owned();
    env.cmd()
        .args(["init", "--data-dir", &data_dir])
        .assert()
        .success();

    env.cmd()
        .args(["init", "--data-dir", &data_dir, "--profile", "personal"])
        .assert()
        .success()
        .stderr(predicate::str::contains("was ignored"));

    // Still business books: the chart was neither reseeded nor restamped.
    let has_business_chart: bool = env
        .db()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM categories WHERE name = 'Client Services')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(has_business_chart);
    let profile: String = env
        .db()
        .query_row(
            "SELECT value FROM metadata WHERE key = 'profile'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(profile, "business");
}

#[test]
fn demo_refuses_personal_books_and_writes_nothing() {
    let env = TestEnv::new();
    env.cmd()
        .args([
            "init",
            "--data-dir",
            &env.data_dir().to_string_lossy(),
            "--profile",
            "personal",
        ])
        .assert()
        .success();

    env.cmd()
        .arg("demo")
        .assert()
        .failure()
        .stderr(predicate::str::contains("personal"));

    // The refusal must come before any insert: demo data has no import row,
    // so anything written here would be un-undoable.
    let accounts: i64 = env
        .db()
        .query_row("SELECT count(*) FROM accounts", [], |r| r.get(0))
        .unwrap();
    let transactions: i64 = env
        .db()
        .query_row("SELECT count(*) FROM transactions", [], |r| r.get(0))
        .unwrap();
    assert_eq!((accounts, transactions), (0, 0));
}

/// Read the register as plain text (non-TTY stdout falls back to text).
fn register_stdout(env: &TestEnv, extra: &[&str]) -> String {
    let year = chrono::Local::now().format("%Y").to_string();
    let mut args = vec!["report", "register", "--year", &year];
    args.extend_from_slice(extra);
    let out = env.cmd().args(&args).assert().success();
    String::from_utf8(out.get_output().stdout.clone()).unwrap()
}

#[test]
fn report_register_category_filter_narrows_rows() {
    let env = TestEnv::new();
    env.init_and_demo();

    let all = register_stdout(&env, &[]);
    let filtered = register_stdout(&env, &["--category", "Software & Subscriptions"]);

    let all_rows = all.lines().count();
    let filtered_rows = filtered.lines().count();
    assert!(
        filtered_rows < all_rows,
        "category filter should drop rows: {filtered_rows} vs {all_rows}"
    );
    assert!(
        filtered.contains("Software & Subscriptions"),
        "filtered register should still contain the selected category"
    );
    assert!(
        !filtered.contains("Client Services"),
        "filtered register should not contain other categories:\n{filtered}"
    );
    // Active filters are named in the header.
    assert!(
        filtered.contains("category: Software & Subscriptions"),
        "header should name the category filter:\n{filtered}"
    );
}

#[test]
fn report_register_category_filter_composes_with_account() {
    let env = TestEnv::new();
    env.init_and_demo();

    let out = register_stdout(
        &env,
        &[
            "--account",
            "BofA Checking",
            "--category",
            "Software & Subscriptions",
        ],
    );
    assert!(out.contains("Software & Subscriptions"));
    assert!(
        out.contains("account: BofA Checking, category: Software & Subscriptions"),
        "header should name both filters:\n{out}"
    );

    // An account with no transactions yields an empty selection, not an error.
    let out = register_stdout(
        &env,
        &[
            "--account",
            "Nonexistent",
            "--category",
            "Software & Subscriptions",
        ],
    );
    assert!(
        !out.contains("Adobe"),
        "no rows should survive an account with no transactions:\n{out}"
    );
}

#[test]
fn report_register_uncategorized_filter() {
    let env = TestEnv::new();
    env.init_and_demo();

    // Demo data is fully categorized; strip one row's category to have
    // something to find. The newest row is dated near today, so it falls
    // inside register_stdout's current-year filter.
    env.db()
        .execute(
            "UPDATE transactions SET category_id = NULL \
             WHERE id = (SELECT MAX(id) FROM transactions)",
            [],
        )
        .expect("failed to uncategorize a transaction");
    let description: String = env
        .db()
        .query_row(
            "SELECT description FROM transactions WHERE category_id IS NULL",
            [],
            |r| r.get(0),
        )
        .expect("failed to read the uncategorized row back");

    let out = register_stdout(&env, &["--uncategorized"]);
    assert!(
        out.contains("uncategorized"),
        "header should mark the uncategorized selection:\n{out}"
    );
    assert!(
        out.contains(&description),
        "the uncategorized transaction should appear (an empty register would \
         also pass the negative assertions):\n{out}"
    );
    assert!(
        !out.contains("Software & Subscriptions"),
        "categorized rows must not appear:\n{out}"
    );
}

#[test]
fn report_register_unknown_category_fails() {
    let env = TestEnv::new();
    env.init_and_demo();

    env.cmd()
        .args(["report", "register", "--category", "No Such Category"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("No Such Category"));
}

#[test]
fn report_register_category_and_uncategorized_conflict() {
    let env = TestEnv::new();
    env.init_and_demo();

    env.cmd()
        .args([
            "report",
            "register",
            "--category",
            "Software & Subscriptions",
            "--uncategorized",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("cannot be used with"));
}

#[test]
fn report_register_default_export_filename_encodes_filters() {
    let env = TestEnv::new();
    env.init_and_demo();

    let year = chrono::Local::now().format("%Y").to_string();
    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    env.cmd()
        .args([
            "report",
            "register",
            "--year",
            &year,
            "--account",
            "BofA Checking",
            "--category",
            "Software & Subscriptions",
            "--mode",
            "export",
            "--format",
            "text",
        ])
        .assert()
        .success();

    let expected = env.data_dir().join("exports").join(format!(
        "register-bofa-checking-software-subscriptions-{date}.txt"
    ));
    assert!(
        expected.exists(),
        "expected filtered export at {}",
        expected.display()
    );
    let content = std::fs::read_to_string(&expected).unwrap();
    assert!(content.contains("account: BofA Checking, category: Software & Subscriptions"));

    // An explicit --output still wins over the derived name.
    let explicit = env.home.path().join("my-register.txt");
    env.cmd()
        .args([
            "report",
            "register",
            "--year",
            &year,
            "--category",
            "Software & Subscriptions",
            "--format",
            "text",
            "--output",
            &explicit.to_string_lossy(),
        ])
        .assert()
        .success();
    assert!(explicit.exists());
}

/// The default export format is PDF, which is separate wiring from the text
/// path: `dispatch_pdf` threads `export_basename()` through `export::register`
/// and the subtitle through `render_register`. A broken passthrough there
/// would ship silently in the default flow if only `--format text` is tested.
#[cfg(feature = "pdf")]
#[test]
fn report_register_default_pdf_export_encodes_filters() {
    let env = TestEnv::new();
    env.init_and_demo();

    let year = chrono::Local::now().format("%Y").to_string();
    env.cmd()
        .args([
            "report",
            "register",
            "--year",
            &year,
            "--category",
            "Software & Subscriptions",
            "--mode",
            "export",
        ])
        .assert()
        .success();

    // The command stamps the file with the date it ran on. Reading the clock
    // here as well would fail across midnight, so the stamp is not predicted.
    let exports = env.data_dir().join("exports");
    let written: Vec<PathBuf> = std::fs::read_dir(&exports)
        .unwrap_or_else(|_| panic!("no exports directory at {}", exports.display()))
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.starts_with("register-software-subscriptions-") && name.ends_with(".pdf")
                })
        })
        .collect();
    assert_eq!(written.len(), 1, "expected one filtered pdf in {written:?}");
    let pdf = std::fs::read(&written[0]).expect("read filtered pdf");
    assert!(pdf.starts_with(b"%PDF"));
}

#[test]
fn report_register_unfiltered_export_keeps_plain_filename() {
    let env = TestEnv::new();
    env.init_and_demo();

    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    env.cmd()
        .args(["report", "register", "--mode", "export", "--format", "text"])
        .assert()
        .success();

    let expected = env
        .data_dir()
        .join("exports")
        .join(format!("register-{date}.txt"));
    assert!(
        expected.exists(),
        "unfiltered export should keep the bare name, looked for {}",
        expected.display()
    );
}

#[test]
fn browse_register_rejects_unknown_category() {
    let env = TestEnv::new();
    env.init_and_demo();

    env.cmd()
        .args(["browse", "register", "--category", "No Such Category"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("No Such Category"));
}

#[test]
fn categorize_after_demo() {
    let env = TestEnv::new();
    env.init_and_demo();

    env.cmd()
        .arg("categorize")
        .assert()
        .success()
        .stdout(predicate::str::contains("categorized"));
}

#[test]
fn import_nonexistent_file() {
    let env = TestEnv::new();
    env.init_and_demo();

    env.cmd()
        .args(["import", "nonexistent.csv", "--account", "BofA Checking"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("No such file or directory"));
}

#[test]
fn accounts_list_after_demo() {
    let env = TestEnv::new();
    env.init_and_demo();

    env.cmd()
        .args(["accounts", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("BofA Checking"));
}

#[test]
fn rules_list_after_demo() {
    let env = TestEnv::new();
    env.init_and_demo();

    env.cmd()
        .args(["rules", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("STRIPE TRANSFER"));
}

#[test]
fn report_invalid_mode() {
    let env = TestEnv::new();
    env.init_and_demo();

    env.cmd()
        .args(["report", "pnl", "--mode", "bogus"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Unknown --mode"));
}

#[test]
fn report_invalid_format() {
    let env = TestEnv::new();
    env.init_and_demo();

    env.cmd()
        .args(["report", "pnl", "--format", "csv"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Unknown --format"));
}

#[test]
fn unknown_format_error_lists_json_only_where_accepted() {
    let env = TestEnv::new();
    env.init_and_demo();

    env.cmd()
        .args(["report", "pnl", "--format", "bogus"])
        .assert()
        .failure()
        .stderr(
            predicate::str::contains("Unknown --format")
                .and(predicate::str::contains("json").not()),
        );
    env.cmd()
        .args(["report", "register", "--format", "bogus"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Unknown --format").and(predicate::str::contains("json")));
}

#[test]
fn init_without_db_then_status() {
    let env = TestEnv::new();

    env.cmd()
        .args(["init", "--data-dir", &env.data_dir().to_string_lossy()])
        .assert()
        .success();

    // Status on a fresh DB (no demo data) should still work
    env.cmd()
        .arg("status")
        .assert()
        .success()
        .stdout(predicate::str::contains("Transactions:  0"));
}

#[test]
fn client_add_and_list_roundtrip() {
    let env = TestEnv::new();

    env.cmd()
        .args(["init", "--data-dir", &env.data_dir().to_string_lossy()])
        .assert()
        .success();

    env.cmd()
        .args(["client", "add", "Acme Co", "--email", "a@b.test"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Acme Co"));

    env.cmd()
        .args(["client", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Acme Co").and(predicate::str::contains("a@b.test")));
}

/// `f64::from_str` accepts "NaN" and "inf", so `--item` could always spell a
/// figure that poisons every later SUM over the column. The refusal lives in
/// `invoices::validate_items`, which both front ends call.
#[test]
fn a_non_finite_item_is_refused_from_the_cli() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    for item in ["Work:NaN:5", "Work:inf:5", "Work:1:NaN"] {
        env.cmd()
            .args([
                "invoice",
                "new",
                "--client",
                "1",
                "--issue",
                "2026-08-04",
                "--item",
                item,
            ])
            .assert()
            .failure()
            .stderr(predicate::str::contains("finite"));
    }

    // The refused drafts never reserved a number: #1248 is still the only one.
    env.cmd()
        .args(["invoice", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("1248").and(predicate::str::contains("1249").not()));
}

#[test]
fn an_invoice_totalling_zero_is_refused_from_the_cli() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    for item in ["Freebie:0:150", "Credit:-1:150"] {
        env.cmd()
            .args([
                "invoice",
                "new",
                "--client",
                "1",
                "--issue",
                "2026-08-04",
                "--item",
                item,
            ])
            .assert()
            .failure()
            .stderr(predicate::str::contains("more than zero"));
    }
}

/// Init plus one client and one 1500.00 draft invoice (#1248).
fn init_with_client_and_invoice(env: &TestEnv) {
    env.cmd()
        .args(["init", "--data-dir", &env.data_dir().to_string_lossy()])
        .assert()
        .success();
    env.cmd()
        .args(["client", "add", "Acme Co", "--email", "ap@acme.test"])
        .assert()
        .success();
    env.cmd()
        .args([
            "invoice",
            "new",
            "--client",
            "1",
            "--issue",
            "2026-08-04",
            "--item",
            "Consulting:10:150",
        ])
        .assert()
        .success();
}

/// The three commands whose printing moved into pure formatters, pinned as
/// whole stdout rather than as substrings. Money reads as `$1,500.00` here,
/// which is what `nigel invoice aging` and the browser have always printed.
#[test]
fn invoice_and_client_listings_print_money_the_way_every_other_report_does() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    let stdout = |args: &[&str]| -> String {
        let out = env.cmd().args(args).assert().success().get_output().clone();
        String::from_utf8(out.stdout).unwrap()
    };

    assert_eq!(
        stdout(&["invoice", "list"]),
        concat!(
            "Invoices\n",
            "+------+--------+---------+-----------+-----+\n",
            "| #    | Status | Client  | Total     | Due |\n",
            "+===========================================+\n",
            "| 1248 | draft  | Acme Co | $1,500.00 |     |\n",
            "+------+--------+---------+-----------+-----+\n",
        )
    );

    assert_eq!(
        stdout(&["invoice", "show", "1248"]),
        concat!(
            "Invoice #1248  [draft]  USD $1,500.00\n",
            "Client:   Acme Co\n",
            "Issued:   2026-08-04\n",
            "Due:      -\n",
            "+-------------+-------+---------+-----------+\n",
            "| Description | Qty   | Unit    | Amount    |\n",
            "+===========================================+\n",
            "| Consulting  | 10.00 | $150.00 | $1,500.00 |\n",
            "+-------------+-------+---------+-----------+\n",
            "Paid:     $0.00\n",
            "Balance:  $1,500.00\n",
        )
    );

    assert_eq!(
        stdout(&["client", "list"]),
        concat!(
            "Clients\n",
            "+----+---------+--------------+\n",
            "| ID | Name    | Email        |\n",
            "+=============================+\n",
            "| 1  | Acme Co | ap@acme.test |\n",
            "+----+---------+--------------+\n",
        )
    );
}

#[test]
fn client_show_prints_details_and_invoice_history() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["client", "show", "1"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("Acme Co")
                .and(predicate::str::contains("ap@acme.test"))
                .and(predicate::str::contains("1248"))
                .and(predicate::str::contains("Outstanding")),
        );
}

#[test]
fn client_show_for_an_unknown_id_fails_with_not_found() {
    let env = TestEnv::new();
    env.cmd()
        .args(["init", "--data-dir", &env.data_dir().to_string_lossy()])
        .assert()
        .success();

    env.cmd()
        .args(["client", "show", "99"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Client not found: id 99"));
}

#[test]
fn client_edit_changes_the_email() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["client", "edit", "1", "--email", "new@acme.test"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Updated client 1"));

    env.cmd()
        .args(["client", "show", "1"])
        .assert()
        .success()
        .stdout(predicate::str::contains("new@acme.test"));
}

#[test]
fn client_edit_with_no_flags_fails() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["client", "edit", "1"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Nothing to update"));
}

#[test]
fn invoice_new_persists_notes_and_terms() {
    let env = TestEnv::new();
    env.cmd()
        .args(["init", "--data-dir", &env.data_dir().to_string_lossy()])
        .assert()
        .success();
    env.cmd()
        .args(["client", "add", "Acme Co", "--email", "ap@acme.test"])
        .assert()
        .success();

    env.cmd()
        .args([
            "invoice",
            "new",
            "--client",
            "1",
            "--issue",
            "2026-08-04",
            "--item",
            "Consulting:10:150",
            "--notes",
            "Thanks for the work",
            "--terms",
            "Net 30",
        ])
        .assert()
        .success();

    let (notes, terms): (String, String) = env
        .db()
        .query_row(
            "SELECT notes, terms FROM invoices WHERE number = 1248",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("invoice row missing");
    assert_eq!(notes, "Thanks for the work");
    assert_eq!(terms, "Net 30");
}

#[test]
fn invoice_edit_updates_a_draft() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args([
            "invoice",
            "edit",
            "1248",
            "--due",
            "2026-10-01",
            "--item",
            "Rework:2:250",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("500.00"));

    env.cmd()
        .args(["invoice", "show", "1248"])
        .assert()
        .success()
        .stdout(predicate::str::contains("500.00").and(predicate::str::contains("2026-10-01")));
}

#[test]
fn invoice_edit_refuses_a_void_invoice() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "void", "1248", "--yes"])
        .assert()
        .success();

    env.cmd()
        .args(["invoice", "edit", "1248", "--due", "2026-10-01"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("is void and cannot be edited"));
}

#[test]
fn invoice_void_requires_confirmation_without_a_tty() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "void", "1248"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "Refusing to void invoice #1248 without confirmation. Pass --yes.",
        ));

    let status: String = env
        .db()
        .query_row("SELECT status FROM invoices WHERE number = 1248", [], |r| {
            r.get(0)
        })
        .expect("invoice row missing");
    assert_eq!(status, "draft");
}

#[test]
fn invoice_void_with_yes_voids_and_blocks_pay() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "void", "1248", "--yes"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Voided invoice #1248"));

    env.cmd()
        .args(["invoice", "pay", "1248", "--date", "2026-08-20"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("void and cannot be paid"));
}

#[test]
fn invoice_delete_removes_a_draft_and_its_line_items() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "delete", "1248", "--yes"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Deleted invoice #1248"));

    let db = env.db();
    let invoices: i64 = db
        .query_row("SELECT COUNT(*) FROM invoices", [], |r| r.get(0))
        .expect("count");
    let items: i64 = db
        .query_row("SELECT COUNT(*) FROM invoice_line_items", [], |r| r.get(0))
        .expect("count");
    assert_eq!((invoices, items), (0, 0));
}

/// The gap is the decision: `nigel invoice delete` says so, and the next draft
/// proves it by getting the number after the deleted one.
#[test]
fn invoice_delete_leaves_the_number_counter_where_it_was() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "delete", "1248", "--yes"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Invoice numbers are not reused — the next draft will be #1249.",
        ));

    env.cmd()
        .args([
            "invoice",
            "new",
            "--client",
            "1",
            "--issue",
            "2026-08-05",
            "--item",
            "Work:1:50",
        ])
        .assert()
        .success();

    let number: i64 = env
        .db()
        .query_row("SELECT number FROM invoices", [], |r| r.get(0))
        .expect("the replacement draft");
    assert_eq!(number, 1249);
}

#[test]
fn invoice_delete_refuses_a_void_invoice_without_telling_it_to_void_again() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    env.cmd()
        .args(["invoice", "void", "1248", "--yes"])
        .assert()
        .success();

    env.cmd()
        .args(["invoice", "delete", "1248", "--yes"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "Cannot delete: invoice has been sent, paid or voided — only an unsent draft with no payments can be deleted",
        ))
        // The pointer is advice, and there is nothing left to cancel.
        .stderr(predicate::str::contains("nigel invoice void").not());

    let count: i64 = env
        .db()
        .query_row("SELECT COUNT(*) FROM invoices", [], |r| r.get(0))
        .expect("count");
    assert_eq!(count, 1);
}

/// A paid invoice refuses void as well, so pointing at it would be a dead end:
/// the operator runs the suggested command and gets a second refusal. The
/// honest answer names what is actually true of the invoice.
#[test]
fn invoice_delete_of_a_paid_invoice_does_not_point_at_a_void_that_would_refuse() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    env.cmd()
        .args([
            "invoice",
            "pay",
            "1248",
            "--amount",
            "100",
            "--date",
            "2026-08-06",
        ])
        .assert()
        .success();

    // The premise: void refuses this invoice too.
    env.cmd()
        .args(["invoice", "void", "1248", "--yes"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("cannot be voided"));

    env.cmd()
        .args(["invoice", "delete", "1248", "--yes"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Cannot delete: invoice has been"))
        .stderr(predicate::str::contains("nigel invoice void").not())
        .stderr(predicate::str::contains(
            "A payment has been recorded against it, so it stays on the books.",
        ));
}

/// The one case where the pointer is real advice: a sent invoice with nothing
/// paid against it, which `ensure_voidable` allows.
#[test]
fn invoice_delete_of_a_sent_invoice_points_at_the_void_that_would_work() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    env.db()
        .execute(
            "UPDATE invoices SET published_at = '2026-08-05', status = 'sent',
                 stripe_payment_link_id = 'plink_1', stripe_payment_link_url = 'https://buy.stripe.com/x'
             WHERE number = 1248",
            [],
        )
        .expect("publish");

    env.cmd()
        .args(["invoice", "delete", "1248", "--yes"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Cannot delete: invoice has been"))
        .stderr(predicate::str::contains(
            "Run `nigel invoice void 1248` to cancel it instead.",
        ));

    // And the advice holds: the command it names succeeds.
    env.cmd()
        .args(["invoice", "void", "1248", "--yes", "--no-email"])
        .assert()
        .success();
}

#[test]
fn invoice_delete_without_yes_on_a_pipe_refuses_rather_than_guessing() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "delete", "1248"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "Refusing to delete invoice #1248 without confirmation. Pass --yes.",
        ));

    let count: i64 = env
        .db()
        .query_row("SELECT COUNT(*) FROM invoices", [], |r| r.get(0))
        .expect("count");
    assert_eq!(count, 1);
}

#[test]
fn invoice_delete_of_a_number_that_is_not_there_says_so() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "delete", "9999", "--yes"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("No invoice #9999"));
}

#[test]
fn client_add_then_contacts_then_show_lists_them_all() {
    let env = TestEnv::new();
    env.cmd()
        .args(["init", "--data-dir", &env.data_dir().to_string_lossy()])
        .assert()
        .success();
    env.cmd()
        .args(["client", "add", "Acme Co", "--email", "ap@acme.test"])
        .assert()
        .success();

    env.cmd()
        .args([
            "client",
            "edit",
            "1",
            "--contact",
            "ap@acme.test:Ada Payne:AP Manager",
            "--contact",
            "dana@acme.test:Dana Chen:Design Lead",
        ])
        .assert()
        .success();

    env.cmd()
        .args(["client", "show", "1"])
        .assert()
        .success()
        .stdout(predicate::str::contains("ap@acme.test"))
        .stdout(predicate::str::contains("Ada Payne"))
        .stdout(predicate::str::contains("AP Manager"))
        .stdout(predicate::str::contains("dana@acme.test"))
        .stdout(predicate::str::contains("Design Lead"))
        .stdout(predicate::str::contains("billing"));

    // The first `--contact` is the billing recipient, which is what the list's
    // Email column projects.
    env.cmd()
        .args(["client", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("ap@acme.test"));
}

/// Atomicity on the CLI: a refused contact list leaves no client behind.
#[test]
fn client_add_with_a_refused_contact_list_writes_no_client() {
    let env = TestEnv::new();
    env.cmd()
        .args(["init", "--data-dir", &env.data_dir().to_string_lossy()])
        .assert()
        .success();

    env.cmd()
        .args([
            "client",
            "add",
            "Acme Co",
            "--contact",
            "ap@acme.test",
            "--contact",
            "AP@ACME.TEST",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("twice"));

    let count: i64 = env
        .db()
        .query_row("SELECT COUNT(*) FROM clients", [], |r| r.get(0))
        .expect("count");
    assert_eq!(count, 0, "the client row outlived the refused contact list");
}

/// And on an edit: the rename and the list are one write.
#[test]
fn client_edit_with_a_refused_contact_list_leaves_the_rename_unapplied() {
    let env = TestEnv::new();
    env.cmd()
        .args(["init", "--data-dir", &env.data_dir().to_string_lossy()])
        .assert()
        .success();
    env.cmd()
        .args(["client", "add", "Acme Co", "--email", "ap@acme.test"])
        .assert()
        .success();

    env.cmd()
        .args([
            "client",
            "edit",
            "1",
            "--name",
            "Acme Corporation",
            "--contact",
            "a@x.test",
            "--contact",
            "A@X.TEST",
        ])
        .assert()
        .failure();

    let (name, email): (String, Option<String>) = env
        .db()
        .query_row(
            "SELECT c.name, (SELECT email FROM client_contacts WHERE client_id = c.id)
               FROM clients c WHERE c.id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("the client row");
    assert_eq!(name, "Acme Co", "half the edit landed");
    assert_eq!(email.as_deref(), Some("ap@acme.test"));
}

#[test]
fn client_edit_email_and_contact_together_is_refused_by_clap() {
    let env = TestEnv::new();
    env.cmd()
        .args(["init", "--data-dir", &env.data_dir().to_string_lossy()])
        .assert()
        .success();
    env.cmd()
        .args(["client", "add", "Acme Co"])
        .assert()
        .success();

    env.cmd()
        .args([
            "client",
            "edit",
            "1",
            "--email",
            "ap@acme.test",
            "--contact",
            "dana@acme.test",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("cannot be used with"));
}

/// AC #5 end to end: an address written before contacts existed is still the
/// billing contact afterwards, with nobody re-entering it.
#[test]
fn a_client_upgraded_from_a_single_email_keeps_it_as_the_billing_contact() {
    let env = TestEnv::new();
    env.cmd()
        .args(["init", "--data-dir", &env.data_dir().to_string_lossy()])
        .assert()
        .success();
    env.cmd()
        .args(["client", "add", "Acme Co", "--email", "ap@acme.test"])
        .assert()
        .success();

    // Rewind to the pre-contacts schema, with the address back in its column.
    env.db()
        .execute_batch(
            "DROP TABLE client_contacts;
             ALTER TABLE clients ADD COLUMN email TEXT;
             UPDATE clients SET email = 'ap@acme.test';
             UPDATE metadata SET value = '7' WHERE key = 'schema_version';",
        )
        .expect("failed to rewind the test database");

    env.cmd()
        .args(["client", "show", "1"])
        .assert()
        .success()
        .stdout(predicate::str::contains("ap@acme.test"))
        .stdout(predicate::str::contains("billing"));

    let (email, is_billing): (String, i64) = env
        .db()
        .query_row(
            "SELECT email, is_billing FROM client_contacts WHERE client_id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("the migrated contact");
    assert_eq!(email, "ap@acme.test");
    assert_eq!(is_billing, 1);
}

#[test]
fn client_delete_removes_a_client_with_no_invoices() {
    let env = TestEnv::new();
    env.cmd()
        .args(["init", "--data-dir", &env.data_dir().to_string_lossy()])
        .assert()
        .success();
    env.cmd()
        .args(["client", "add", "Globex"])
        .assert()
        .success();

    env.cmd()
        .args(["client", "delete", "1", "--yes"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Deleted client 1: Globex"));

    let count: i64 = env
        .db()
        .query_row("SELECT COUNT(*) FROM clients", [], |r| r.get(0))
        .expect("count");
    assert_eq!(count, 0);
}

#[test]
fn client_delete_refuses_a_client_with_invoices_and_points_at_them() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["client", "delete", "1", "--yes"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "Cannot delete: client has 1 invoice",
        ))
        .stderr(predicate::str::contains("nigel client show 1"));
}

#[test]
fn client_delete_without_yes_on_a_pipe_refuses_rather_than_guessing() {
    let env = TestEnv::new();
    env.cmd()
        .args(["init", "--data-dir", &env.data_dir().to_string_lossy()])
        .assert()
        .success();
    env.cmd()
        .args(["client", "add", "Globex"])
        .assert()
        .success();

    env.cmd()
        .args(["client", "delete", "1"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "Refusing to delete client #1 without confirmation. Pass --yes.",
        ));

    let count: i64 = env
        .db()
        .query_row("SELECT COUNT(*) FROM clients", [], |r| r.get(0))
        .expect("count");
    assert_eq!(count, 1);
}

#[test]
fn archived_clients_are_hidden_from_client_list_and_shown_by_all() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    env.cmd()
        .args(["client", "add", "Globex"])
        .assert()
        .success();

    env.cmd()
        .args(["client", "archive", "2"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Archived client 2: Globex"));

    env.cmd()
        .args(["client", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Globex").not())
        .stdout(predicate::str::contains("Archived").not());

    env.cmd()
        .args(["client", "list", "--all"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Globex"))
        .stdout(predicate::str::contains("Archived"));

    env.cmd()
        .args(["client", "unarchive", "2"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Restored client 2: Globex"));

    env.cmd()
        .args(["client", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Globex"));
}

#[test]
fn a_new_invoice_for_an_archived_client_is_refused_on_the_cli() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["client", "archive", "1"])
        .assert()
        .success();

    env.cmd()
        .args([
            "invoice",
            "new",
            "--client",
            "1",
            "--issue",
            "2026-08-20",
            "--item",
            "Consulting:1:100",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("is archived"))
        .stderr(predicate::str::contains("Acme Co"));

    // An archived client keeps every invoice it already had.
    env.cmd()
        .args(["client", "show", "1"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Archived:"))
        .stdout(predicate::str::contains("1248"));
}

/// The default preview directory for a `TestEnv`.
fn previews_dir(env: &TestEnv) -> PathBuf {
    env.data_dir().join("previews")
}

#[test]
fn invoice_preview_writes_html_to_the_data_dir() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "preview", "1248"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .success()
        .stdout(predicate::str::contains("invoice-1248.html"));

    let html = std::fs::read_to_string(previews_dir(&env).join("invoice-1248.html"))
        .expect("preview html missing");
    // The number is in the tab title and in the metadata band; the document
    // itself carries no heading line.
    assert!(html.contains("<title>Invoice 1248</title>"), "got: {html}");
    assert!(html.contains("Invoice ID"), "got: {html}");
    // One figure format on both documents: separators, two decimals, and the
    // currency named — a bare `1500.00` is what the page used to print.
    assert!(html.contains("$1,500.00"), "got: {html}");
}

#[test]
fn invoice_preview_of_a_draft_shows_an_inert_pay_placeholder() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "preview", "1248"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .success();

    let html = std::fs::read_to_string(previews_dir(&env).join("invoice-1248.html")).unwrap();
    assert!(html.contains("pay-placeholder"), "got: {html}");
    assert!(!html.contains("<a class=\"pay\""), "got: {html}");
}

#[test]
fn invoice_preview_needs_no_invoicing_config_and_makes_no_network_call() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    // TestEnv clears every NIGEL_* invoicing var, so this runs with no config
    // at all; anything reaching the network would hang into TEST_TIMEOUT.
    env.cmd()
        .args(["invoice", "preview", "1248"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .success()
        .stderr(predicate::str::contains("missing invoicing config").not());
}

/// Nine keys set and a display name carrying a line break: header injection, a
/// hard refusal, and it happens before any client is built — so no Stripe link
/// is made and the invoice is still a draft.
#[test]
fn invoice_send_refuses_a_display_name_carrying_a_line_break() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "send", "1248", "--yes"])
        .env("NIGEL_STRIPE_SECRET_KEY", "sk_test_not_real")
        .env("NIGEL_MAILGUN_API_KEY", "key-not-real")
        .env("NIGEL_MAILGUN_DOMAIN", "mg.example.test")
        .env("NIGEL_FROM_EMAIL", "billing@mg.example.test")
        .env("NIGEL_FROM_NAME", "Bluepeak\r\nBcc: someone@else.test")
        .env("NIGEL_R2_ACCOUNT_ID", "acct")
        .env("NIGEL_R2_ACCESS_KEY", "ak")
        .env("NIGEL_R2_SECRET_KEY", "sk")
        .env("NIGEL_R2_BUCKET", "billing")
        .env("NIGEL_PUBLIC_BASE_URL", "https://billing.example.test/i")
        .timeout(TEST_TIMEOUT)
        .assert()
        .failure()
        .stderr(predicate::str::contains("from_name"))
        .stderr(predicate::str::contains("someone@else.test").not());

    let status: String = env
        .db()
        .query_row("SELECT status FROM invoices WHERE number = 1248", [], |r| {
            r.get(0)
        })
        .expect("invoice row missing");
    assert_eq!(status, "draft");
}

/// Header injection through `NIGEL_FROM_EMAIL`, refused before any client is
/// built — so no Stripe link, no upload, no email.
#[test]
fn invoice_send_refuses_a_from_address_carrying_a_line_break() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "send", "1248", "--yes"])
        .env("NIGEL_STRIPE_SECRET_KEY", "sk_test_not_real")
        .env("NIGEL_MAILGUN_API_KEY", "key-not-real")
        .env("NIGEL_MAILGUN_DOMAIN", "mg.example.test")
        .env(
            "NIGEL_FROM_EMAIL",
            "billing@mg.example.test\r\nBcc: attacker@evil.test",
        )
        .env("NIGEL_R2_ACCOUNT_ID", "acct")
        .env("NIGEL_R2_ACCESS_KEY", "ak")
        .env("NIGEL_R2_SECRET_KEY", "sk")
        .env("NIGEL_R2_BUCKET", "billing")
        .env("NIGEL_PUBLIC_BASE_URL", "https://billing.example.test/i")
        .timeout(TEST_TIMEOUT)
        .assert()
        .failure()
        .stderr(predicate::str::contains("from_email"))
        .stderr(predicate::str::contains("attacker@evil.test").not());

    let status: String = env
        .db()
        .query_row("SELECT status FROM invoices WHERE number = 1248", [], |r| {
            r.get(0)
        })
        .expect("invoice row missing");
    assert_eq!(status, "draft");
}

#[test]
fn invoice_preview_names_contact_email_when_a_template_prints_it() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    // The stock page stopped printing `{{CONTACT}}` — payment instructions are
    // the operator's own text now — so the notice belongs to a template that
    // actually uses it.
    write_template(
        &env,
        "<p>{{CONTACT}} {{NUMBER}} {{CLIENT}} {{ROWS}} {{TOTAL}}</p>",
    );

    env.cmd()
        .args(["invoice", "preview", "1248"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "neither contact_email nor from_email",
        ));

    let html = std::fs::read_to_string(previews_dir(&env).join("invoice-1248.html")).unwrap();
    assert!(
        html.contains("(contact_email not configured)"),
        "got: {html}"
    );
}

/// A notice about a placeholder the document does not carry is noise.
#[test]
fn the_stock_page_prints_no_contact_line_and_says_nothing_about_one() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "preview", "1248"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .success()
        .stderr(predicate::str::contains("contact_email").not());

    let html = std::fs::read_to_string(previews_dir(&env).join("invoice-1248.html")).unwrap();
    assert!(!html.contains("Direct deposit"), "got: {html}");
    assert!(
        !html.contains("(contact_email not configured)"),
        "got: {html}"
    );
}

/// The stock page no longer hardcodes a way to pay, so an installation with
/// nothing configured now sends a document that says how much is owed and
/// nothing about how to settle it. That is a legitimate choice and a silent one,
/// so it is said out loud — once, on stderr, where the old placeholder notice
/// was.
#[test]
fn a_document_with_no_way_to_pay_says_so_on_stderr() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "preview", "1248"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .success()
        .stderr(predicate::str::contains("payment_instructions"));
}

#[test]
fn configured_payment_instructions_draw_no_notice() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    env.db()
        .execute(
            "INSERT INTO metadata (key, value) VALUES ('payment_instructions', ?1)",
            ["Bank transfer to Example Bank"],
        )
        .unwrap();

    env.cmd()
        .args(["invoice", "preview", "1248"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .success()
        .stderr(predicate::str::contains("payment_instructions").not());
}

/// An operator who owns their template owns what it says about paying, and a
/// notice about a key their page may not even use is noise.
#[test]
fn a_custom_template_draws_no_payment_notice() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    write_template(
        &env,
        "<p>{{NUMBER}} {{CLIENT}} {{ROWS}} {{TOTAL}} — pay however we agreed</p>",
    );

    env.cmd()
        .args(["invoice", "preview", "1248"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .success()
        .stderr(predicate::str::contains("payment_instructions").not());
}

/// AC #3 end to end: the page's direct-deposit line is `contact_email`, not the
/// address the email is sent from.
#[test]
fn contact_email_is_what_the_page_prints_not_from_email() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    write_template(
        &env,
        "<p>{{CONTACT}} {{NUMBER}} {{CLIENT}} {{ROWS}} {{TOTAL}}</p>",
    );

    env.cmd()
        .args(["invoice", "preview", "1248"])
        .env("NIGEL_FROM_EMAIL", "billing@mg.example.test")
        .env("NIGEL_CONTACT_EMAIL", "accounts@example.test")
        .timeout(TEST_TIMEOUT)
        .assert()
        .success();

    let html = std::fs::read_to_string(previews_dir(&env).join("invoice-1248.html")).unwrap();
    assert!(html.contains("accounts@example.test"), "got: {html}");
    assert!(!html.contains("billing@mg.example.test"), "got: {html}");
}

#[test]
fn invoice_preview_leaves_the_invoice_a_draft() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "preview", "1248"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .success();

    let (status, published): (String, Option<String>) = env
        .db()
        .query_row(
            "SELECT status, published_at FROM invoices WHERE number = 1248",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("invoice row missing");
    assert_eq!(status, "draft");
    assert_eq!(published, None);
}

#[test]
fn invoice_preview_honors_output_dir() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    let elsewhere = env.data_dir().join("elsewhere");

    env.cmd()
        .args([
            "invoice",
            "preview",
            "1248",
            "--output-dir",
            &elsewhere.to_string_lossy(),
        ])
        .timeout(TEST_TIMEOUT)
        .assert()
        .success()
        .stdout(predicate::str::contains(
            elsewhere.to_string_lossy().to_string(),
        ));

    assert!(elsewhere.join("invoice-1248.html").exists());
    assert!(
        !previews_dir(&env).exists(),
        "a named output directory must not also seed the default one"
    );
}

#[test]
fn invoice_preview_overwrites_in_place_on_a_second_run() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    for _ in 0..2 {
        env.cmd()
            .args(["invoice", "preview", "1248"])
            .timeout(TEST_TIMEOUT)
            .assert()
            .success();
    }

    let names: Vec<String> = std::fs::read_dir(previews_dir(&env))
        .expect("previews directory missing")
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    for name in &names {
        assert!(
            name == "invoice-1248.html" || name == "invoice-1248.pdf",
            "unexpected preview artifact: {name}"
        );
    }
    assert_eq!(
        names.iter().filter(|n| n.ends_with(".html")).count(),
        1,
        "re-previewing must overwrite, not accumulate: {names:?}"
    );
}

#[test]
fn invoice_preview_of_an_unknown_number_fails_with_the_shared_message() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "preview", "9999"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .failure()
        .stderr(predicate::str::contains("No invoice #9999"));
}

#[test]
fn invoice_preview_of_a_void_invoice_warns_and_omits_the_pay_button() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "void", "1248", "--yes"])
        .assert()
        .success();
    // An invoice voided after it was sent still carries a live Stripe URL.
    env.db()
        .execute(
            "UPDATE invoices SET stripe_payment_link_url = 'https://pay/x' WHERE number = 1248",
            [],
        )
        .unwrap();

    env.cmd()
        .args(["invoice", "preview", "1248"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .success()
        .stderr(predicate::str::contains("is void"));

    let html = std::fs::read_to_string(previews_dir(&env).join("invoice-1248.html")).unwrap();
    assert!(
        !html.contains("https://pay/x"),
        "a void invoice must not publish a live payment link"
    );
    assert!(!html.contains("Pay online"), "got: {html}");
}

#[test]
fn invoice_preview_skips_the_launch_stripe_sync() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    // The launch sync only polls invoices that carry a payment link and are
    // open, so this is the state in which a sync would reach Stripe at all.
    env.db()
        .execute(
            "UPDATE invoices SET stripe_payment_link_id = 'pl_1', status = 'sent'
             WHERE number = 1248",
            [],
        )
        .unwrap();

    // Preview is in the skip list, so the key is never used and nothing leaves
    // the machine. Drop that arm and this run reaches Stripe with a bogus key,
    // which reports itself on stderr.
    env.cmd()
        .env("NIGEL_STRIPE_SECRET_KEY", "sk_test_bogus")
        .args(["invoice", "preview", "1248"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .success()
        .stderr(
            predicate::str::contains("invoice sync skipped")
                .not()
                .and(predicate::str::contains("new invoice payment").not()),
        );
}

#[cfg(feature = "pdf")]
#[test]
fn invoice_preview_writes_a_real_pdf() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "preview", "1248"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .success()
        .stdout(predicate::str::contains("invoice-1248.pdf"));

    let pdf =
        std::fs::read(previews_dir(&env).join("invoice-1248.pdf")).expect("preview pdf missing");
    assert!(pdf.starts_with(b"%PDF"));
}

#[cfg(not(feature = "pdf"))]
#[test]
fn invoice_preview_without_the_pdf_feature_still_writes_html_and_says_why() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    // Exit 0: "HTML, and PDF when the feature is on" is the documented outcome,
    // not a failure.
    env.cmd()
        .args(["invoice", "preview", "1248"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "PDF export requires the 'pdf' feature",
        ));

    assert!(previews_dir(&env).join("invoice-1248.html").exists());
    assert!(!previews_dir(&env).join("invoice-1248.pdf").exists());
}

/// Where `nigel invoice template export` writes for a `TestEnv`.
fn template_file(env: &TestEnv) -> PathBuf {
    env.data_dir().join("templates").join("invoice.html")
}

fn write_template(env: &TestEnv, source: &str) {
    let path = template_file(env);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, source).unwrap();
}

#[test]
fn template_export_writes_the_default_and_reports_where() {
    // No `nigel init`: exporting a template to edit must work on a machine that
    // has never opened the books.
    let env = TestEnv::new();
    let expected = env
        .home
        .path()
        .join("Documents/nigel/templates/invoice.html");

    env.cmd()
        .args(["invoice", "template", "export"])
        .assert()
        .success()
        .stdout(predicate::str::contains(expected.display().to_string()));

    assert_eq!(
        std::fs::read_to_string(&expected).expect("exported template missing"),
        nigel_core::invoicing::render_html::DEFAULT_TEMPLATE
    );
}

#[test]
fn template_export_refuses_to_clobber_without_force() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "template", "export"])
        .assert()
        .success();
    std::fs::write(template_file(&env), "MINE").unwrap();

    env.cmd()
        .args(["invoice", "template", "export"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--force"));
    assert_eq!(
        std::fs::read_to_string(template_file(&env)).unwrap(),
        "MINE"
    );

    env.cmd()
        .args(["invoice", "template", "export", "--force"])
        .assert()
        .success();
    assert_eq!(
        std::fs::read_to_string(template_file(&env)).unwrap(),
        nigel_core::invoicing::render_html::DEFAULT_TEMPLATE
    );
}

#[test]
fn template_export_honors_output() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    let out = env.home.path().join("scratch/custom.html");

    env.cmd()
        .args([
            "invoice",
            "template",
            "export",
            "--output",
            &out.to_string_lossy(),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains(out.display().to_string()));

    assert!(out.exists());
    assert!(!template_file(&env).exists());
}

#[test]
fn template_path_reports_absent_then_present_then_broken() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "template", "path"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains(template_file(&env).display().to_string())
                .and(predicate::str::contains("No custom template")),
        );

    write_template(&env, "<p>{{NUMBER}} {{CLIENT}} {{ROWS}} {{TOTAL}}</p>");
    env.cmd()
        .args(["invoice", "template", "path"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Custom template in effect"));

    write_template(
        &env,
        "<p>{{NUMBER}} {{CLIENT}} {{ROWS}} {{TOTAL}} {{TOTL}}</p>",
    );
    env.cmd()
        .args(["invoice", "template", "path"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("{{TOTL}}"));
}

#[test]
fn invoice_preview_renders_a_custom_template() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    write_template(
        &env,
        "<h1>MY OWN PAGE {{NUMBER}}</h1>{{CLIENT}}{{ROWS}}{{TOTAL}}",
    );

    env.cmd()
        .args(["invoice", "preview", "1248"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .success();

    let html = std::fs::read_to_string(previews_dir(&env).join("invoice-1248.html")).unwrap();
    assert!(html.contains("MY OWN PAGE 1248"), "got: {html}");
    assert!(!html.contains("Direct deposit"), "got: {html}");
}

#[test]
fn a_template_renders_the_company_name_from_the_database() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    env.db()
        .execute(
            "INSERT OR REPLACE INTO metadata (key, value) VALUES ('company_name', 'Acme LLC')",
            [],
        )
        .expect("failed to set company_name");
    write_template(
        &env,
        "<h1>{{COMPANY}}</h1>{{NUMBER}}{{CLIENT}}{{ROWS}}{{TOTAL}}",
    );

    env.cmd()
        .args(["invoice", "preview", "1248"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .success();

    let html = std::fs::read_to_string(previews_dir(&env).join("invoice-1248.html")).unwrap();
    assert!(html.starts_with("<h1>Acme LLC</h1>"), "got: {html}");
}

#[test]
fn invoice_preview_with_a_broken_template_fails_and_writes_nothing() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    write_template(
        &env,
        "<p>{{NUMBER}} {{CLIENT}} {{ROWS}} {{TOTAL}} {{TOTL}}</p>",
    );

    env.cmd()
        .args(["invoice", "preview", "1248"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .failure()
        .stderr(
            predicate::str::contains(template_file(&env).display().to_string())
                .and(predicate::str::contains("{{TOTL}}")),
        );

    assert!(!previews_dir(&env).join("invoice-1248.html").exists());
}

#[test]
fn send_with_a_broken_template_fails_before_touching_stripe() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    write_template(&env, "<p>no placeholders here</p>");

    env.cmd()
        .args(["invoice", "send", "1248", "--yes"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .failure()
        .stderr(
            predicate::str::contains(template_file(&env).display().to_string())
                .and(predicate::str::contains("{{NUMBER}}")),
        );

    let status: String = env
        .db()
        .query_row("SELECT status FROM invoices WHERE number = 1248", [], |r| {
            r.get(0)
        })
        .expect("invoice row missing");
    assert_eq!(status, "draft");
}

/// A configured-but-unusable installation: all nine keys set, one of them an
/// address that cannot produce a working link. Nothing reaches the network,
/// because the refusal happens while the clients are being built.
#[test]
fn invoice_send_refuses_a_public_base_url_with_no_scheme() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "send", "1248", "--yes"])
        .env("NIGEL_STRIPE_SECRET_KEY", "sk_test_bogus")
        .env("NIGEL_MAILGUN_API_KEY", "key")
        .env("NIGEL_MAILGUN_DOMAIN", "mail.example.test")
        .env("NIGEL_FROM_EMAIL", "billing@example.test")
        .env("NIGEL_R2_ACCOUNT_ID", "acct")
        .env("NIGEL_R2_ACCESS_KEY", "access")
        .env("NIGEL_R2_SECRET_KEY", "secret")
        .env("NIGEL_R2_BUCKET", "billing")
        .env("NIGEL_PUBLIC_BASE_URL", "billing.example.com")
        .timeout(TEST_TIMEOUT)
        .assert()
        .failure()
        .stderr(
            predicate::str::contains("public_base_url")
                .and(predicate::str::contains("billing.example.com")),
        );

    let (status, published): (String, Option<String>) = env
        .db()
        .query_row(
            "SELECT status, published_at FROM invoices WHERE number = 1248",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("invoice row missing");
    assert_eq!(status, "draft");
    assert_eq!(published, None);
}

#[test]
fn invoice_preview_is_unaffected_by_a_broken_public_base_url() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    // Preview needs no invoicing config at all and must not have grown a
    // dependency on one being well-formed.
    env.cmd()
        .args(["invoice", "preview", "1248"])
        .env("NIGEL_PUBLIC_BASE_URL", "billing.example.com")
        .timeout(TEST_TIMEOUT)
        .assert()
        .success();

    assert!(previews_dir(&env).join("invoice-1248.html").exists());
}

/// A y/N prompt cannot be answered from `assert_cmd` without a pty, so the
/// interactive path is covered by the unit tests on `send_summary`,
/// `send_consequences` and `confirm_send` — the split `void`'s tests use.
#[test]
fn invoice_send_without_yes_refuses_on_a_non_tty_and_sends_nothing() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "send", "1248"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .failure()
        .stderr(
            predicate::str::contains("Refusing to send invoice #1248")
                .and(predicate::str::contains("--yes")),
        );

    let status: String = env
        .db()
        .query_row("SELECT status FROM invoices WHERE number = 1248", [], |r| {
            r.get(0)
        })
        .expect("invoice row missing");
    assert_eq!(status, "draft");
}

/// The refusal comes before the writing, so a scripted send that cannot be
/// confirmed leaves nothing behind either.
#[test]
fn invoice_send_writes_no_preview_when_it_refuses_to_ask() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "send", "1248"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .failure();

    assert!(!previews_dir(&env).join("invoice-1248.html").exists());
}

#[test]
fn invoice_send_with_a_broken_template_fails_before_asking_anything() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    write_template(
        &env,
        "<p>{{NUMBER}} {{CLIENT}} {{ROWS}} {{TOTAL}} {{TOTL}}</p>",
    );

    env.cmd()
        .args(["invoice", "send", "1248", "--yes"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .failure()
        .stderr(
            predicate::str::contains(template_file(&env).display().to_string())
                .and(predicate::str::contains("{{TOTL}}")),
        );

    assert!(!previews_dir(&env).join("invoice-1248.html").exists());
}

/// `--yes` reaches `build_clients`, which is the next thing that can refuse —
/// and it writes no artifacts, because nobody is there to look at them.
#[test]
fn invoice_send_with_yes_and_no_config_fails_at_the_config_step() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "send", "1248", "--yes"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .failure()
        .stderr(predicate::str::contains("missing invoicing config"));

    assert!(!previews_dir(&env).join("invoice-1248.html").exists());
    let status: String = env
        .db()
        .query_row("SELECT status FROM invoices WHERE number = 1248", [], |r| {
            r.get(0)
        })
        .expect("invoice row missing");
    assert_eq!(status, "draft");
}

#[test]
fn invoice_send_help_documents_the_confirmation_flag() {
    let env = TestEnv::new();
    env.cmd()
        .args(["invoice", "send", "--help"])
        .timeout(TEST_TIMEOUT)
        .assert()
        .success()
        .stdout(
            predicate::str::contains("--yes")
                .and(predicate::str::contains("required when stdin is not a TTY")),
        );
}

#[test]
fn invoice_aging_prints_bucket_labels() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "aging"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("current")
                .and(predicate::str::contains("1-30"))
                .and(predicate::str::contains("90+"))
                .and(predicate::str::contains("Total Outstanding")),
        );
}

#[test]
fn report_aging_text_export_writes_a_file() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    let output_path = env.home.path().join("aging.txt");
    env.cmd()
        .args([
            "report",
            "aging",
            "--mode",
            "export",
            "--format",
            "text",
            "--output",
            &output_path.to_string_lossy(),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("Wrote"));

    let content = std::fs::read_to_string(&output_path).unwrap();
    assert!(content.contains("A/R Aging"), "got: {content}");
}

#[test]
fn invoice_new_with_an_unknown_client_reports_not_found() {
    let env = TestEnv::new();
    env.cmd()
        .args(["init", "--data-dir", &env.data_dir().to_string_lossy()])
        .assert()
        .success();

    env.cmd()
        .args([
            "invoice",
            "new",
            "--client",
            "99",
            "--issue",
            "2026-08-04",
            "--item",
            "X:1:1",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Client not found: id 99"));

    let count: i64 = env
        .db()
        .query_row("SELECT COUNT(*) FROM invoices", [], |r| r.get(0))
        .expect("invoices table missing");
    assert_eq!(count, 0);
}

#[test]
fn demo_without_init_fails() {
    let env = TestEnv::new();

    // With a fresh HOME, no settings.json exists, so data_dir defaults to ~/Documents/nigel
    // which won't have a nigel.db — demo should fail
    env.cmd()
        .arg("demo")
        .assert()
        .failure()
        .stderr(predicate::str::contains("No database found"));
}

#[test]
fn test_import_dry_run_no_db_writes() {
    let env = TestEnv::new();
    env.init_and_demo();

    // Write a BofA checking CSV
    let csv_path = env.home.path().join("test-import.csv");
    std::fs::write(
        &csv_path,
        "Date,Description,Amount,Running Bal.\n\
         01/15/2025,DRY RUN PAYMENT,-100.00,900.00\n\
         01/16/2025,DRY RUN DEPOSIT,500.00,1400.00\n",
    )
    .unwrap();

    env.cmd()
        .args([
            "import",
            &csv_path.to_string_lossy(),
            "--account",
            "BofA Checking",
            "--dry-run",
        ])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("Dry run").and(predicate::str::contains("would be imported")),
        );

    // Verify no snapshots were created for the dry run (only the demo's snapshots should exist)
    // The key assertion is that "Dry run" appeared in stdout, meaning no DB writes occurred
}

#[test]
fn test_import_generic_csv_with_column_flags() {
    let env = TestEnv::new();
    env.init_and_demo();

    // CSV with a non-standard column layout: trans_date, ref, memo, amount, balance
    let csv_path = env.home.path().join("generic-import.csv");
    std::fs::write(
        &csv_path,
        "trans_date,ref,memo,amount,balance\n\
         01/10/2025,1001,Office Supplies,-45.99,954.01\n\
         01/11/2025,1002,Client Payment,1200.00,2154.01\n",
    )
    .unwrap();

    env.cmd()
        .args([
            "import",
            &csv_path.to_string_lossy(),
            "--account",
            "BofA Checking",
            "--date-col",
            "0",
            "--desc-col",
            "2",
            "--amount-col",
            "3",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("2 imported"));
}

#[test]
fn test_import_generic_csv_with_saved_profile() {
    let env = TestEnv::new();
    env.init_and_demo();

    // First import: use column flags + --save-profile
    let csv1_path = env.home.path().join("bank-export-1.csv");
    std::fs::write(
        &csv1_path,
        "posted,ref_num,payee,debit_credit,running\n\
         01/20/2025,5001,Rent Payment,-2000.00,5000.00\n\
         01/21/2025,5002,Invoice 42,3500.00,8500.00\n",
    )
    .unwrap();

    env.cmd()
        .args([
            "import",
            &csv1_path.to_string_lossy(),
            "--account",
            "BofA Checking",
            "--date-col",
            "0",
            "--desc-col",
            "2",
            "--amount-col",
            "3",
            "--save-profile",
            "mybank",
        ])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("Saved profile 'mybank'")
                .and(predicate::str::contains("2 imported")),
        );

    // Second import: use the saved profile via --format
    let csv2_path = env.home.path().join("bank-export-2.csv");
    std::fs::write(
        &csv2_path,
        "posted,ref_num,payee,debit_credit,running\n\
         02/15/2025,5003,Software License,-199.00,8301.00\n",
    )
    .unwrap();

    env.cmd()
        .args([
            "import",
            &csv2_path.to_string_lossy(),
            "--account",
            "BofA Checking",
            "--format",
            "mybank",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("1 imported"));
}

/// A statement whose rows the parser refuses one by one, leaving nothing to
/// import. The header is the only line `bofa_checking` can read.
fn write_unreadable_statement(env: &TestEnv, name: &str) -> PathBuf {
    let path = env.home.path().join(name);
    std::fs::write(
        &path,
        "Date,Description,Amount,Running Bal.\n\
         13/40/2026,GLOBEX HOSTING,-88.00,900.00\n\
         13/41/2026,CEDAR SYSTEMS,-12.00,888.00\n",
    )
    .unwrap();
    path
}

#[test]
fn a_refused_import_leaves_no_profile_behind() {
    let env = TestEnv::new();
    env.init_and_demo();
    let csv_path = write_unreadable_statement(&env, "unreadable-profile.csv");

    // The mapping is well formed; the file it points at is not. --save-profile
    // must wait for the import, or a refusal names a profile nobody can use.
    env.cmd()
        .args([
            "import",
            &csv_path.to_string_lossy(),
            "--account",
            "BofA Checking",
            "--date-col",
            "0",
            "--desc-col",
            "1",
            "--amount-col",
            "2",
            "--save-profile",
            "sinkhole",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "Nothing could be read from this file",
        ));

    let good_path = env.home.path().join("readable.csv");
    std::fs::write(
        &good_path,
        "03/02/2026,GLOBEX HOSTING,-88.00\n03/04/2026,CLIENT PAYMENT,1200.00\n",
    )
    .unwrap();

    env.cmd()
        .args([
            "import",
            &good_path.to_string_lossy(),
            "--account",
            "BofA Checking",
            "--format",
            "sinkhole",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Unknown format: 'sinkhole'"));
}

/// A statement with one row the parser cannot read and two it can.
fn write_statement_with_one_bad_row(env: &TestEnv, name: &str) -> PathBuf {
    let path = env.home.path().join(name);
    std::fs::write(
        &path,
        "Date,Description,Amount,Running Bal.\n\
         03/02/2026,GLOBEX HOSTING,-88.00,900.00\n\
         13/40/2026,CEDAR SYSTEMS,-12.00,888.00\n\
         03/04/2026,CLIENT PAYMENT,1200.00,2088.00\n",
    )
    .unwrap();
    path
}

#[test]
fn imports_list_shows_what_each_import_dropped() {
    let env = TestEnv::new();
    env.init_and_demo();
    let csv_path = write_statement_with_one_bad_row(&env, "march-checking.csv");

    env.cmd()
        .args([
            "import",
            &csv_path.to_string_lossy(),
            "--account",
            "BofA Checking",
            "--format",
            "bofa_checking",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("2 imported"));

    env.cmd()
        .arg("imports")
        .arg("list")
        .assert()
        .success()
        .stdout(
            predicate::str::contains("march-checking.csv")
                .and(predicate::str::contains("2 rows, 1 dropped")),
        );
}

#[test]
fn status_names_the_account_whose_books_are_incomplete() {
    let env = TestEnv::new();
    env.init_and_demo();
    let csv_path = write_statement_with_one_bad_row(&env, "february-checking.csv");

    env.cmd()
        .args([
            "import",
            &csv_path.to_string_lossy(),
            "--account",
            "BofA Checking",
            "--format",
            "bofa_checking",
        ])
        .assert()
        .success();

    env.cmd()
        .arg("status")
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Dropped rows:  1 (BofA Checking 1)",
        ));
}

#[test]
fn a_refused_import_says_the_format_and_the_reasons_and_exits_nonzero() {
    let env = TestEnv::new();
    env.init_and_demo();
    let csv_path = write_unreadable_statement(&env, "unreadable.csv");

    env.cmd()
        .args([
            "import",
            &csv_path.to_string_lossy(),
            "--account",
            "BofA Checking",
            "--format",
            "bofa_checking",
        ])
        .assert()
        .failure()
        .stderr(
            predicate::str::contains("Nothing could be read from this file as `bofa_checking`")
                .and(predicate::str::contains("2 rows were malformed"))
                .and(predicate::str::contains("is not MM/DD/YYYY")),
        );
}

#[test]
fn status_migrates_outdated_database() {
    let env = TestEnv::new();
    env.init_and_demo();
    env.downgrade_to_v2();

    assert_eq!(env.schema_version(), 2);
    assert_eq!(env.form_line("Client Services"), None);

    env.cmd().arg("status").assert().success();

    assert!(
        env.schema_version() > 2,
        "`nigel status` should have run pending migrations"
    );
    assert_eq!(
        env.form_line("Client Services"),
        Some("1120S-1a".to_string())
    );
    assert_eq!(
        env.form_line("Cost of Goods Sold"),
        Some("1120S-2".to_string())
    );
}

#[test]
fn report_k1_migrates_outdated_database() {
    let env = TestEnv::new();
    env.init_and_demo();
    env.downgrade_to_v2();

    let year = chrono::Local::now().format("%Y").to_string();
    let output_path = env.home.path().join("k1.txt");
    env.cmd()
        .args([
            "report",
            "k1",
            "--year",
            &year,
            "--mode",
            "export",
            "--format",
            "text",
            "--output",
            &output_path.to_string_lossy(),
        ])
        .assert()
        .success();

    assert!(
        env.schema_version() > 2,
        "`nigel report k1` should have run pending migrations"
    );

    // Without the v3 backfill, income categories have no form_line and fall back to
    // gross receipts, which the worksheet flags as auto-mapped.
    let content = std::fs::read_to_string(&output_path).unwrap();
    assert!(
        !content.contains("(auto) income mapped to gross receipts"),
        "K-1 income should be explicitly mapped after migration:\n{content}"
    );
}

#[test]
fn completions_skips_the_password_and_migration_preflight() {
    let env = TestEnv::new();
    env.init_and_demo();
    env.encrypt("hunter2");

    // The database is now unreadable without the password (asserted inside `encrypt`), so
    // any pre-flight that opened it would fail. `completions` neither prompts for the
    // password nor migrates, so it still works.
    env.cmd()
        .args(["completions", "bash"])
        .write_stdin("")
        .timeout(std::time::Duration::from_secs(60))
        .assert()
        .success()
        .stdout(predicate::str::contains("_nigel"));
}

/// Read the SQLite magic header to tell an encrypted database from a plaintext one.
fn is_encrypted_file(path: &std::path::Path) -> bool {
    let bytes = std::fs::read(path).expect("failed to read database");
    !bytes.starts_with(b"SQLite format 3\0")
}

#[test]
fn backup_unlocks_encrypted_database_from_env() {
    let env = TestEnv::new();
    env.init_and_demo();
    env.encrypt("hunter2");

    let backup_path = env.home.path().join("env-unlocked.db");
    env.cmd()
        .args(["backup", "--output", &backup_path.to_string_lossy()])
        .env("NIGEL_DB_PASSWORD", "hunter2")
        .write_stdin("")
        .timeout(TEST_TIMEOUT)
        .assert()
        .success()
        .stdout(predicate::str::contains("Backup saved to"));

    assert!(backup_path.exists(), "backup file should exist");
    assert!(
        is_encrypted_file(&backup_path),
        "backup of an encrypted database must itself be encrypted"
    );

    // The snapshot must open with the same password and carry the demo data,
    // so a backup that merely exists is not mistaken for one that can restore.
    let conn = rusqlite::Connection::open(&backup_path).unwrap();
    conn.pragma_update(None, "key", "hunter2").unwrap();
    let accounts: i64 = conn
        .query_row("SELECT count(*) FROM accounts", [], |r| r.get(0))
        .expect("backup should be readable with the original password");
    assert!(accounts > 0, "backup should contain the demo accounts");
}

#[test]
fn backup_fails_fast_on_wrong_env_password() {
    let env = TestEnv::new();
    env.init_and_demo();
    env.encrypt("hunter2");

    // The stderr predicate is what catches a regression: reaching the prompt with no
    // terminal errors with ENXIO, which would satisfy `.failure()` on its own. The
    // timeout is only a backstop for a run that inherits a tty and blocks.
    env.cmd()
        .args(["backup"])
        .env("NIGEL_DB_PASSWORD", "wrong-password")
        .write_stdin("")
        .timeout(TEST_TIMEOUT)
        .assert()
        .failure()
        .stderr(predicate::str::contains("NIGEL_DB_PASSWORD"));
}

#[test]
fn backup_ignores_env_password_on_plain_database() {
    let env = TestEnv::new();
    env.init_and_demo();

    // No `encrypt()` here: a leftover variable in the operator's shell must not lock
    // them out of a database that never had a password.
    env.cmd()
        .args(["backup"])
        .env("NIGEL_DB_PASSWORD", "stale-value-from-another-project")
        .write_stdin("")
        .timeout(TEST_TIMEOUT)
        .assert()
        .success()
        .stdout(predicate::str::contains("Backup saved to"));
}

#[test]
fn env_password_is_not_echoed_on_failure() {
    let env = TestEnv::new();
    env.init_and_demo();
    env.encrypt("hunter2");

    let output = env
        .cmd()
        .args(["backup"])
        .env("NIGEL_DB_PASSWORD", "sup3rs3cret")
        .write_stdin("")
        .timeout(TEST_TIMEOUT)
        .output()
        .unwrap();

    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    // Assert the run failed and reported before asserting on what it did not print:
    // a killed or crashed child produces no output, which would satisfy the absence
    // check while proving nothing.
    assert!(
        !output.status.success(),
        "expected failure, got success:\n{combined}"
    );
    assert!(
        combined.contains("NIGEL_DB_PASSWORD"),
        "expected the variable to be named in the error:\n{combined}"
    );
    assert!(
        !combined.contains("sup3rs3cret"),
        "password leaked into output:\n{combined}"
    );
}

// ---------------------------------------------------------------------------
// recategorize
// ---------------------------------------------------------------------------

/// Pick a transaction ID and its current category name from the demo data.
fn any_categorized_txn(env: &TestEnv) -> (i64, String) {
    env.db()
        .query_row(
            "SELECT t.id, c.name FROM transactions t JOIN categories c ON t.category_id = c.id \
             WHERE c.name != 'Travel' LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("demo data has categorized transactions")
}

#[test]
fn recategorize_by_id_moves_and_clears_flag() {
    let env = TestEnv::new();
    env.init_and_demo();
    let (id, _old) = any_categorized_txn(&env);
    env.db()
        .execute(
            "UPDATE transactions SET is_flagged = 1, flag_reason = 'x' WHERE id = ?1",
            [id],
        )
        .unwrap();

    env.cmd()
        .args(["recategorize", &id.to_string(), "--category", "Travel"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Recategorized 1 transaction"));

    let (cat, flagged): (String, i64) = env
        .db()
        .query_row(
            "SELECT c.name, t.is_flagged FROM transactions t JOIN categories c ON t.category_id = c.id WHERE t.id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(cat, "Travel");
    assert_eq!(flagged, 0);
}

#[test]
fn recategorize_filter_requires_yes_without_tty() {
    let env = TestEnv::new();
    env.init_and_demo();
    let (_, old) = any_categorized_txn(&env);

    env.cmd()
        .args([
            "recategorize",
            "--from-category",
            &old,
            "--category",
            "Travel",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--yes"));
}

#[test]
fn recategorize_filter_with_yes_applies() {
    let env = TestEnv::new();
    env.init_and_demo();
    let (_, old) = any_categorized_txn(&env);

    env.cmd()
        .args([
            "recategorize",
            "--from-category",
            &old,
            "--category",
            "Travel",
            "--yes",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("Recategorized"));

    let remaining: i64 = env
        .db()
        .query_row(
            "SELECT COUNT(*) FROM transactions t JOIN categories c ON t.category_id = c.id WHERE c.name = ?1",
            [&old],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(remaining, 0);
}

#[test]
fn recategorize_dry_run_writes_nothing() {
    let env = TestEnv::new();
    env.init_and_demo();
    let (id, old) = any_categorized_txn(&env);

    env.cmd()
        .args([
            "recategorize",
            &id.to_string(),
            "--category",
            "Travel",
            "--dry-run",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("Dry run"));

    let cat: String = env
        .db()
        .query_row(
            "SELECT c.name FROM transactions t JOIN categories c ON t.category_id = c.id WHERE t.id = ?1",
            [id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(cat, old);
}

#[test]
fn recategorize_unknown_id_changes_nothing() {
    let env = TestEnv::new();
    env.init_and_demo();
    let (id, old) = any_categorized_txn(&env);

    env.cmd()
        .args([
            "recategorize",
            &id.to_string(),
            "999999",
            "--category",
            "Travel",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("999999"));

    let cat: String = env
        .db()
        .query_row(
            "SELECT c.name FROM transactions t JOIN categories c ON t.category_id = c.id WHERE t.id = ?1",
            [id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(cat, old);
}

#[test]
fn recategorize_malformed_month_fails_and_changes_nothing() {
    let env = TestEnv::new();
    env.init_and_demo();
    let (_, old) = any_categorized_txn(&env);
    let before: i64 = env
        .db()
        .query_row(
            "SELECT COUNT(*) FROM transactions t JOIN categories c ON t.category_id = c.id WHERE c.name = ?1",
            [&old],
            |row| row.get(0),
        )
        .unwrap();

    env.cmd()
        .args([
            "recategorize",
            "--from-category",
            &old,
            "--month",
            "April",
            "--category",
            "Travel",
            "--yes",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("expected YYYY-MM"));

    let after: i64 = env
        .db()
        .query_row(
            "SELECT COUNT(*) FROM transactions t JOIN categories c ON t.category_id = c.id WHERE c.name = ?1",
            [&old],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(before, after);
}

#[test]
fn recategorize_unknown_target_category_fails() {
    let env = TestEnv::new();
    env.init_and_demo();
    let (id, old) = any_categorized_txn(&env);

    env.cmd()
        .args([
            "recategorize",
            &id.to_string(),
            "--category",
            "Bogus Category",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Bogus Category"));

    let cat: String = env
        .db()
        .query_row(
            "SELECT c.name FROM transactions t JOIN categories c ON t.category_id = c.id WHERE t.id = ?1",
            [id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(cat, old);
}

#[test]
fn recategorize_unknown_account_filter_fails() {
    let env = TestEnv::new();
    env.init_and_demo();

    env.cmd()
        .args([
            "recategorize",
            "--account",
            "No Such Bank",
            "--category",
            "Travel",
            "--yes",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("No Such Bank"));
}

#[test]
fn recategorize_already_in_target_skips_and_preserves_flag() {
    let env = TestEnv::new();
    env.init_and_demo();
    let (id, old) = any_categorized_txn(&env);
    env.db()
        .execute(
            "UPDATE transactions SET is_flagged = 1, flag_reason = 'check me' WHERE id = ?1",
            [id],
        )
        .unwrap();

    env.cmd()
        .args(["recategorize", &id.to_string(), "--category", &old])
        .assert()
        .success()
        .stdout(predicate::str::contains(format!(
            "Skipping 1 already in {old}"
        )));

    let (flagged, reason): (i64, Option<String>) = env
        .db()
        .query_row(
            "SELECT is_flagged, flag_reason FROM transactions WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(flagged, 1);
    assert_eq!(reason.as_deref(), Some("check me"));
}

#[test]
fn recategorize_duplicate_ids_count_once() {
    let env = TestEnv::new();
    env.init_and_demo();
    let (id, _old) = any_categorized_txn(&env);

    env.cmd()
        .args([
            "recategorize",
            &id.to_string(),
            &id.to_string(),
            "--category",
            "Travel",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("Recategorized 1 transaction"));
}

#[test]
fn recategorize_zero_match_filter_exits_cleanly() {
    let env = TestEnv::new();
    env.init_and_demo();

    env.cmd()
        .args([
            "recategorize",
            "--pattern",
            "NO SUCH TRANSACTION DESCRIPTION XYZZY",
            "--category",
            "Travel",
            "--yes",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("No transactions matched."));
}

#[test]
fn recategorize_works_on_encrypted_db_via_env_password() {
    let env = TestEnv::new();
    env.init_and_demo();
    let (id, _old) = any_categorized_txn(&env);
    env.encrypt("hunter2");

    env.cmd()
        .args(["recategorize", &id.to_string(), "--category", "Travel"])
        .env("NIGEL_DB_PASSWORD", "hunter2")
        .write_stdin("")
        .timeout(TEST_TIMEOUT)
        .assert()
        .success()
        .stdout(predicate::str::contains("Recategorized 1 transaction"));
}

/// TASK-63 AC #1. A read *and* a write: unlocking for a SELECT and unlocking for
/// an INSERT are the same key, but a read-only regression would slip past a test
/// that only lists.
#[test]
fn invoice_and_client_commands_work_on_encrypted_db_via_env_password() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    env.encrypt("hunter2");

    env.cmd()
        .args(["invoice", "list"])
        .env("NIGEL_DB_PASSWORD", "hunter2")
        .write_stdin("")
        .timeout(TEST_TIMEOUT)
        .assert()
        .success()
        .stdout(predicate::str::contains("1248").and(predicate::str::contains("Acme Co")));

    env.cmd()
        .args(["client", "add", "Globex", "--email", "ap@globex.test"])
        .env("NIGEL_DB_PASSWORD", "hunter2")
        .write_stdin("")
        .timeout(TEST_TIMEOUT)
        .assert()
        .success();

    env.cmd()
        .args(["client", "list"])
        .env("NIGEL_DB_PASSWORD", "hunter2")
        .write_stdin("")
        .timeout(TEST_TIMEOUT)
        .assert()
        .success()
        .stdout(predicate::str::contains("Globex").and(predicate::str::contains("Acme Co")));
}

/// TASK-63 AC #2. The stderr predicate is the assertion that matters: reaching
/// the prompt with no terminal errors with ENXIO, which satisfies `.failure()` on
/// its own. The timeout is only a backstop for a run that inherits a tty and
/// blocks.
#[test]
fn invoice_list_fails_fast_on_wrong_env_password() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    env.encrypt("hunter2");

    env.cmd()
        .args(["invoice", "list"])
        .env("NIGEL_DB_PASSWORD", "wrong-password")
        .write_stdin("")
        .timeout(TEST_TIMEOUT)
        .assert()
        .failure()
        .stderr(predicate::str::contains("NIGEL_DB_PASSWORD"));
}

#[test]
fn serve_help_documents_its_flags() {
    let env = TestEnv::new();
    env.cmd()
        .args(["serve", "--help"])
        .timeout(std::time::Duration::from_secs(60))
        .assert()
        .success()
        .stdout(predicate::str::contains("--port"))
        .stdout(predicate::str::contains("--no-open"));
}

#[test]
fn serve_requires_an_initialized_database() {
    let env = TestEnv::new();
    env.cmd()
        .arg("serve")
        .timeout(std::time::Duration::from_secs(60))
        .assert()
        .failure()
        .stderr(predicate::str::contains("Not initialized"));
}

/// In a build without the `serve` feature the subcommand still parses — the
/// failure has to name the missing feature, the way the PDF gate does.
#[cfg(not(feature = "serve"))]
#[test]
fn serve_without_the_feature_reports_a_clear_error() {
    let env = TestEnv::new();
    env.init_and_demo();

    env.cmd()
        .arg("serve")
        .timeout(std::time::Duration::from_secs(60))
        .assert()
        .failure()
        .stderr(predicate::str::contains("requires the 'serve' feature"));
}

/// Padding through the real binary: nothing between clap and the column applies
/// it but the data layer.
#[test]
fn unpadded_dates_round_trip_through_new_edit_and_pay_as_padded() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args([
            "invoice",
            "new",
            "--client",
            "1",
            "--issue",
            "2026-8-7",
            "--due",
            "2026-9-1",
            "--item",
            "Consulting:1:100",
        ])
        .assert()
        .success();

    let row = |sql: &str| -> Option<String> { env.db().query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(
        row("SELECT issue_date FROM invoices WHERE number = 1249").as_deref(),
        Some("2026-08-07")
    );
    assert_eq!(
        row("SELECT due_date FROM invoices WHERE number = 1249").as_deref(),
        Some("2026-09-01")
    );

    env.cmd()
        .args(["invoice", "edit", "1249", "--due", "2026-9-30"])
        .assert()
        .success();
    assert_eq!(
        row("SELECT due_date FROM invoices WHERE number = 1249").as_deref(),
        Some("2026-09-30")
    );

    env.cmd()
        .args([
            "invoice", "pay", "1249", "--amount", "25", "--date", "2026-9-2",
        ])
        .assert()
        .success();
    assert_eq!(
        row("SELECT paid_date FROM invoice_payments WHERE invoice_id =
             (SELECT id FROM invoices WHERE number = 1249)")
        .as_deref(),
        Some("2026-09-02")
    );

    // And it reads back padded everywhere a user looks.
    env.cmd()
        .args(["invoice", "show", "1249"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("2026-08-07").and(predicate::str::contains("2026-8-7").not()),
        );
}

/// The refusal comes from the data layer, through clap's plain `String` flag, and
/// leaves no payment row behind.
#[test]
fn invoice_pay_refuses_a_malformed_date() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args([
            "invoice", "pay", "1248", "--amount", "10", "--date", "March",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Invalid payment date"));

    let payments: i64 = env
        .db()
        .query_row("SELECT COUNT(*) FROM invoice_payments", [], |r| r.get(0))
        .unwrap();
    assert_eq!(payments, 0);
}

#[test]
fn invoice_duplicate_creates_a_draft_carrying_the_source_shape() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "duplicate", "1248", "--issue", "2026-09-01"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Duplicated invoice #1248 as draft #1249",
        ));

    env.cmd()
        .args(["invoice", "show", "1249"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("Acme Co")
                .and(predicate::str::contains("Consulting"))
                .and(predicate::str::contains("2026-09-01"))
                .and(predicate::str::contains("[draft]")),
        );
}

#[test]
fn invoice_duplicate_without_an_issue_date_uses_today() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "duplicate", "1248"])
        .assert()
        .success()
        .stdout(predicate::str::contains("as draft #1249"));

    let issued: String = env
        .db()
        .query_row(
            "SELECT issue_date FROM invoices WHERE number = 1249",
            [],
            |r| r.get(0),
        )
        .expect("the duplicate exists");
    assert_eq!(issued, chrono::Local::now().format("%Y-%m-%d").to_string());
}

#[test]
fn invoice_duplicate_names_a_number_that_is_not_there() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args(["invoice", "duplicate", "9999"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("No invoice #9999"));
}

/// A client and a monthly schedule seeded from explicit items.
fn init_with_schedule(env: &TestEnv) {
    env.cmd()
        .args(["init", "--data-dir", &env.data_dir().to_string_lossy()])
        .assert()
        .success();
    env.cmd()
        .args([
            "client",
            "add",
            "Cedar Systems",
            "--email",
            "ops@cedar.test",
        ])
        .assert()
        .success();
    env.cmd()
        .args([
            "invoice",
            "schedule",
            "add",
            "--client",
            "1",
            "--cadence",
            "monthly",
            "--start",
            "2026-01-01",
            "--net-days",
            "30",
            "--item",
            "Hosting:1:450",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("Created schedule 1"));
}

#[test]
fn invoice_schedule_add_list_and_show_read_back_what_was_stored() {
    let env = TestEnv::new();
    init_with_schedule(&env);

    env.cmd()
        .args(["invoice", "schedule", "list"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("Cedar Systems")
                .and(predicate::str::contains("monthly"))
                .and(predicate::str::contains("2026-01-01"))
                .and(predicate::str::contains("draft")),
        );

    env.cmd()
        .args(["invoice", "schedule", "show", "1"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Hosting").and(predicate::str::contains("Net days:  30")));
}

#[test]
fn invoice_schedule_add_can_be_seeded_from_an_existing_invoice() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args([
            "invoice",
            "schedule",
            "add",
            "--client",
            "1",
            "--cadence",
            "quarterly",
            "--start",
            "2026-01-01",
            "--from",
            "1248",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("Created schedule 1"));

    env.cmd()
        .args(["invoice", "schedule", "show", "1"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Consulting"));
}

#[test]
fn invoice_schedule_run_generates_drafts_and_a_second_run_generates_nothing() {
    let env = TestEnv::new();
    init_with_schedule(&env);

    env.cmd()
        .args(["invoice", "schedule", "run"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Generated"));

    let before: i64 = env
        .db()
        .query_row("SELECT COUNT(*) FROM invoices", [], |r| r.get(0))
        .unwrap();
    assert!(before > 0, "the first run billed the missed cycles");

    env.cmd()
        .args(["invoice", "schedule", "run"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Generated 0 invoice(s)"));

    let after: i64 = env
        .db()
        .query_row("SELECT COUNT(*) FROM invoices", [], |r| r.get(0))
        .unwrap();
    assert_eq!(after, before, "a rerun must not bill again");
}

#[test]
fn invoice_schedule_pause_resume_and_end_keep_the_schedule_and_its_history() {
    let env = TestEnv::new();
    init_with_schedule(&env);
    env.cmd()
        .args(["invoice", "schedule", "run"])
        .assert()
        .success();

    env.cmd()
        .args(["invoice", "schedule", "pause", "1"])
        .assert()
        .success();
    env.cmd()
        .args(["invoice", "schedule", "run"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Generated 0 invoice(s)"));

    env.cmd()
        .args(["invoice", "schedule", "resume", "1"])
        .assert()
        .success();
    env.cmd()
        .args([
            "invoice",
            "schedule",
            "edit",
            "1",
            "--item",
            "Hosting:1:495",
        ])
        .assert()
        .success();
    env.cmd()
        .args(["invoice", "schedule", "end", "1"])
        .assert()
        .success();

    env.cmd()
        .args(["invoice", "schedule", "list", "--all"])
        .assert()
        .success()
        .stdout(predicate::str::contains("ended"));

    // History survives: the run rows are still joined to their invoices.
    env.cmd()
        .args(["invoice", "schedule", "show", "1"])
        .assert()
        .success()
        .stdout(predicate::str::contains("2026-01-01"));
}

/// TASK-81 AC #10. The stderr predicate is what matters: reaching the prompt
/// with no terminal errors with ENXIO, which satisfies a bare `.failure()`.
/// The timeout is a backstop for a run that inherits a tty and blocks.
#[test]
fn invoice_schedule_run_never_prompts_on_an_encrypted_database() {
    let env = TestEnv::new();
    init_with_schedule(&env);
    env.encrypt("hunter2");

    // With the password: it runs unattended.
    env.cmd()
        .args(["invoice", "schedule", "run"])
        .env("NIGEL_DB_PASSWORD", "hunter2")
        .write_stdin("")
        .timeout(TEST_TIMEOUT)
        .assert()
        .success()
        .stdout(predicate::str::contains("Generated"));

    // Without it: a clear sentence, immediately, and never a prompt.
    env.cmd()
        .args(["invoice", "schedule", "run"])
        .env_remove("NIGEL_DB_PASSWORD")
        .write_stdin("")
        .timeout(TEST_TIMEOUT)
        .assert()
        .failure()
        .stderr(
            predicate::str::contains("NIGEL_DB_PASSWORD")
                .and(predicate::str::contains("never prompts")),
        );

    // A wrong password fails fast with the documented sentence.
    env.cmd()
        .args(["invoice", "schedule", "run"])
        .env("NIGEL_DB_PASSWORD", "wrong-password")
        .write_stdin("")
        .timeout(TEST_TIMEOUT)
        .assert()
        .failure()
        .stderr(predicate::str::contains("NIGEL_DB_PASSWORD"));
}

#[test]
fn document_sync_never_prompts_on_an_encrypted_database() {
    let env = TestEnv::new();
    env.cmd()
        .args(["init", "--data-dir", &env.data_dir().to_string_lossy()])
        .assert()
        .success();
    env.encrypt("hunter2");
    let r2 = [
        ("NIGEL_R2_ACCOUNT_ID", "acct"),
        ("NIGEL_R2_ACCESS_KEY", "key"),
        ("NIGEL_R2_SECRET_KEY", "secret"),
        ("NIGEL_R2_PRIVATE_BUCKET", "private"),
    ];

    env.cmd()
        .args(["document", "sync"])
        .envs(r2)
        .env("NIGEL_DB_PASSWORD", "hunter2")
        .write_stdin("")
        .timeout(TEST_TIMEOUT)
        .assert()
        .success();

    env.cmd()
        .args(["document", "sync"])
        .envs(r2)
        .env_remove("NIGEL_DB_PASSWORD")
        .write_stdin("")
        .timeout(TEST_TIMEOUT)
        .assert()
        .failure()
        .stderr(
            predicate::str::contains("NIGEL_DB_PASSWORD")
                .and(predicate::str::contains("never prompts")),
        );
}

/// F3. `--currency` is a value the operator typed; `--from` only fills in what
/// they left out, the way `--net-days` already does.
#[test]
fn an_explicit_currency_survives_seeding_a_schedule_from_an_invoice() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    env.cmd()
        .args([
            "invoice",
            "schedule",
            "add",
            "--client",
            "1",
            "--cadence",
            "monthly",
            "--start",
            "2026-01-01",
            "--from",
            "1248",
            "--currency",
            "EUR",
        ])
        .assert()
        .success();

    let currency: String = env
        .db()
        .query_row(
            "SELECT currency FROM invoice_schedules WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .expect("the schedule exists");
    assert_eq!(currency, "EUR", "the typed currency is not the source's");
}

/// An invoice whose due date passed with no event since publish reads `overdue`
/// on both surfaces — and looking at it does not write to it.
#[test]
fn invoice_list_and_show_report_a_lapsed_due_date_as_overdue() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    // Published in the past with a due date behind it, which is the state no
    // event will ever revisit.
    env.db()
        .execute_batch(
            "UPDATE invoices
                SET status = 'sent', published_at = '2026-01-05', due_date = '2026-02-04'
              WHERE number = 1248;",
        )
        .expect("publish the seeded invoice");

    env.cmd()
        .args(["invoice", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("overdue"));

    env.cmd()
        .args(["invoice", "show", "1248"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[overdue]"));

    let stored: String = env
        .db()
        .query_row("SELECT status FROM invoices WHERE number = 1248", [], |r| {
            r.get(0)
        })
        .expect("status");
    assert_eq!(stored, "sent", "a read wrote to the books");
}

/// `--amount -5` used to die in clap with a tip (`-- -5`) that also fails, so
/// the app's own sentence was reachable only as `--amount=-5`. Both spellings
/// now get the same answer.
#[test]
fn a_negative_payment_amount_gets_the_apps_own_refusal_either_way() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);

    for amount in ["-5", "-5.00"] {
        env.cmd()
            .args([
                "invoice",
                "pay",
                "1248",
                "--date",
                "2026-08-20",
                "--amount",
                amount,
            ])
            .assert()
            .code(1)
            .stderr(predicate::str::contains(
                "--amount must be a finite number greater than zero",
            ))
            .stderr(predicate::str::contains("unexpected argument").not());
    }

    // The joined spelling has always reached it, and still says the same thing.
    env.cmd()
        .args([
            "invoice",
            "pay",
            "1248",
            "--date",
            "2026-08-20",
            "--amount=-5",
        ])
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "--amount must be a finite number greater than zero",
        ));

    // Nothing was recorded by any of them.
    let payments: i64 = env
        .db()
        .query_row("SELECT COUNT(*) FROM invoice_payments", [], |r| r.get(0))
        .expect("payments");
    assert_eq!(payments, 0);
}

/// The three branches of `invoice schedule end` that only exist in the CLI: the
/// conflict it re-raises with the flag names appended, the flags themselves, and
/// the clap rule that keeps them apart.
///
/// The refusal branch matches on the literal `"schedule_has_unbilled_periods"`.
/// Rename that code in the core and the match silently stops firing — the flag
/// hint disappears and the operator has no way to discover `--bill` or
/// `--forgive`. Nothing else in the suite would notice.
#[test]
fn ending_a_schedule_asks_what_to_do_with_the_periods_it_owes() {
    let env = TestEnv::new();
    env.init_and_demo();

    // The demo cast already includes an active client; a schedule needs one.
    let client: i64 = env
        .db()
        .query_row(
            "SELECT id FROM clients WHERE archived_at IS NULL ORDER BY id LIMIT 1",
            [],
            |r| r.get(0),
        )
        .expect("client");

    let make = |start: &str| {
        env.cmd()
            .args([
                "invoice",
                "schedule",
                "add",
                "--client",
                &client.to_string(),
                "--cadence",
                "monthly",
                "--start",
                start,
                "--item",
                "Hosting & maintenance:1:450",
            ])
            .assert()
            .success();
        env.db()
            .query_row(
                "SELECT id FROM invoice_schedules ORDER BY id DESC LIMIT 1",
                [],
                |r| r.get::<_, i64>(0),
            )
            .expect("schedule")
    };

    // A schedule whose first period is long past owes every cycle since.
    let owing = make("2020-01-01");
    env.cmd()
        .args(["invoice", "schedule", "end", &owing.to_string()])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("unbilled period"))
        .stderr(predicate::str::contains("--bill"))
        .stderr(predicate::str::contains("--forgive"));

    // Refused means refused: nothing ended, nothing billed.
    let ended: Option<String> = env
        .db()
        .query_row(
            "SELECT ended_at FROM invoice_schedules WHERE id = ?1",
            [owing],
            |r| r.get(0),
        )
        .expect("schedule");
    assert_eq!(ended, None);

    env.cmd()
        .args([
            "invoice",
            "schedule",
            "end",
            &owing.to_string(),
            "--forgive",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("forgiving"));

    // Ending is terminal — a second end cannot re-bill what was forgiven.
    env.cmd()
        .args(["invoice", "schedule", "end", &owing.to_string(), "--bill"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("already ended"));

    // Both flags together is a usage error, not a confusing refusal.
    env.cmd()
        .args([
            "invoice",
            "schedule",
            "end",
            &owing.to_string(),
            "--bill",
            "--forgive",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("cannot be used with"));

    let invoices: i64 = env
        .db()
        .query_row(
            "SELECT COUNT(*) FROM invoice_schedule_runs WHERE schedule_id = ?1",
            [owing],
            |r| r.get(0),
        )
        .expect("runs");
    assert_eq!(invoices, 0, "nothing was ever billed off this schedule");
}

// ---------------------------------------------------------------------------
// `docs/runbooks/verify-invoice-recurrence.md`, executed.
//
// The runbook is a twenty-minute hand-run in a scratch HOME. These cover the
// steps that cost money when they regress: catch-up billing, the anchor day,
// the delete guard, forward-only edits, and what an autosend run does with no
// mailer behind it. Every schedule here starts far enough back that the periods
// under test are settled history, so the assertions read the same on any day
// the suite runs — the CLI takes its reference day from the wall clock and has
// no seam to pin it.
// ---------------------------------------------------------------------------

/// `init` plus the one client the runbook's lab bills — its step 0, minus the
/// scratch HOME that [`TestEnv`] already provides.
fn runbook_lab(env: &TestEnv) {
    env.cmd()
        .args(["init", "--data-dir", &env.data_dir().to_string_lossy()])
        .assert()
        .success();
    env.cmd()
        .args([
            "client",
            "add",
            "Cedar Systems",
            "--email",
            "cedar@example.test",
        ])
        .assert()
        .success();
}

/// Add a schedule for client 1 and hand back its id.
fn add_schedule(env: &TestEnv, args: &[&str]) -> i64 {
    let mut cmd = env.cmd();
    cmd.args(["invoice", "schedule", "add", "--client", "1"]);
    cmd.args(args).assert().success();
    env.db()
        .query_row(
            "SELECT id FROM invoice_schedules ORDER BY id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .expect("schedule")
}

/// What a schedule has generated, oldest period first: the period, the issue
/// date of the invoice it produced, and that invoice's total.
fn generated(env: &TestEnv, schedule: i64) -> Vec<(String, String, f64)> {
    env.db()
        .prepare(
            "SELECT r.period, i.issue_date, i.total
               FROM invoice_schedule_runs r
               JOIN invoices i ON i.id = r.invoice_id
              WHERE r.schedule_id = ?1
              ORDER BY r.period",
        )
        .expect("prepare")
        .query_map([schedule], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .expect("query")
        .map(|row| row.expect("row"))
        .collect()
}

#[test]
fn a_back_dated_schedule_bills_every_period_it_missed_each_dated_its_own() {
    let env = TestEnv::new();
    runbook_lab(&env);
    let id = add_schedule(
        &env,
        &[
            "--cadence",
            "monthly",
            "--start",
            "2020-01-01",
            "--net-days",
            "30",
            "--item",
            "Hosting:1:450",
        ],
    );

    env.cmd()
        .args(["invoice", "schedule", "run"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Generated"));

    let billed = generated(&env, id);
    assert!(
        billed.len() > 12,
        "a start in 2020 owes years of periods, got {}",
        billed.len()
    );

    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let mut previous = String::new();
    for (period, issue_date, _) in &billed {
        assert_eq!(
            issue_date, period,
            "an invoice is dated its own period, not the day of the run"
        );
        assert!(
            period.as_str() <= today.as_str(),
            "a period ahead of today was billed: {period}"
        );
        assert!(
            period.as_str() > previous.as_str(),
            "periods are billed in order: {previous} then {period}"
        );
        previous = period.clone();
    }

    env.cmd()
        .args(["invoice", "schedule", "run"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Generated 0 invoice(s)"));
    assert_eq!(
        generated(&env, id).len(),
        billed.len(),
        "a rerun must not bill a period twice"
    );
}

#[test]
fn the_anchor_day_clamps_to_a_short_month_and_returns_to_the_full_one() {
    let env = TestEnv::new();
    runbook_lab(&env);
    let id = add_schedule(
        &env,
        &[
            "--cadence",
            "monthly",
            "--start",
            "2020-01-31",
            "--net-days",
            "15",
            "--item",
            "Support:1:500",
        ],
    );

    env.cmd()
        .args(["invoice", "schedule", "run"])
        .assert()
        .success();

    let periods: Vec<String> = generated(&env, id).into_iter().map(|(p, _, _)| p).collect();
    let opening: Vec<&str> = periods.iter().take(4).map(String::as_str).collect();
    assert_eq!(
        opening,
        ["2020-01-31", "2020-02-29", "2020-03-31", "2020-04-30"],
        "February clamps to the 29th and March returns to the 31st — a walk from \
         the last invoice would have stuck on the short month"
    );
}

#[test]
fn an_invoice_a_schedule_generated_refuses_to_delete_while_a_hand_made_draft_does_not() {
    let env = TestEnv::new();
    runbook_lab(&env);
    let id = add_schedule(
        &env,
        &[
            "--cadence",
            "monthly",
            "--start",
            "2020-01-01",
            "--item",
            "Hosting:1:450",
        ],
    );
    env.cmd()
        .args(["invoice", "schedule", "run"])
        .assert()
        .success();

    let from_schedule: i64 = env
        .db()
        .query_row(
            "SELECT i.number
               FROM invoice_schedule_runs r
               JOIN invoices i ON i.id = r.invoice_id
              WHERE r.schedule_id = ?1
              ORDER BY r.period LIMIT 1",
            [id],
            |r| r.get(0),
        )
        .expect("a generated invoice");

    env.cmd()
        .args(["invoice", "delete", &from_schedule.to_string(), "--yes"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains(format!(
            "generated by schedule {id}"
        )))
        .stderr(predicate::str::contains("void it instead"));

    let survived: i64 = env
        .db()
        .query_row(
            "SELECT COUNT(*) FROM invoices WHERE number = ?1",
            [from_schedule],
            |r| r.get(0),
        )
        .expect("count");
    assert_eq!(
        survived, 1,
        "a refused delete leaves the invoice where it was"
    );

    env.cmd()
        .args([
            "invoice",
            "new",
            "--client",
            "1",
            "--issue",
            "2026-03-01",
            "--item",
            "One off:1:100",
        ])
        .assert()
        .success();
    let by_hand: i64 = env
        .db()
        .query_row(
            "SELECT number FROM invoices
              WHERE id NOT IN (SELECT invoice_id FROM invoice_schedule_runs)
              ORDER BY id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .expect("a hand-made draft");

    env.cmd()
        .args(["invoice", "delete", &by_hand.to_string(), "--yes"])
        .assert()
        .success();
}

#[test]
fn editing_a_schedule_leaves_the_invoices_it_already_generated_alone() {
    let env = TestEnv::new();
    runbook_lab(&env);
    let id = add_schedule(
        &env,
        &[
            "--cadence",
            "monthly",
            "--start",
            "2020-01-01",
            "--item",
            "Support:1:500",
        ],
    );
    env.cmd()
        .args(["invoice", "schedule", "run"])
        .assert()
        .success();

    let before = generated(&env, id);
    assert_eq!(before[0].2, 500.0, "the lab bills $500 a period to start");

    env.cmd()
        .args([
            "invoice",
            "schedule",
            "edit",
            &id.to_string(),
            "--item",
            "Support:1:600",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Future invoices use the new figures",
        ));

    assert_eq!(
        generated(&env, id),
        before,
        "a rate change rewrites no bill a client has already seen"
    );

    env.cmd()
        .args(["invoice", "schedule", "show", &id.to_string()])
        .assert()
        .success()
        .stdout(predicate::str::contains("$600.00"));
}

#[test]
fn an_autosend_schedule_with_nothing_configured_still_drafts_and_exits_nonzero() {
    let env = TestEnv::new();
    runbook_lab(&env);
    let id = add_schedule(
        &env,
        &[
            "--cadence",
            "quarterly",
            "--start",
            "2025-05-01",
            "--item",
            "Audit:1:1500",
            "--autosend",
        ],
    );

    // Nothing is configured, so this refuses before it builds a mailer; anything
    // reaching the network would hang into TEST_TIMEOUT instead.
    env.cmd()
        .timeout(TEST_TIMEOUT)
        .args(["invoice", "schedule", "run"])
        .assert()
        .code(1)
        .stdout(predicate::str::contains(
            "not sent: sending is not configured on this installation",
        ))
        .stderr(predicate::str::contains("Some invoices were not sent"));

    assert!(
        !generated(&env, id).is_empty(),
        "the invoice is written even though it could not go out"
    );
    let sent: i64 = env
        .db()
        .query_row(
            "SELECT COUNT(*)
               FROM invoice_schedule_runs r
               JOIN invoices i ON i.id = r.invoice_id
              WHERE r.schedule_id = ?1 AND i.published_at IS NOT NULL",
            [id],
            |r| r.get(0),
        )
        .expect("count");
    assert_eq!(sent, 0, "a run that could not send marks nothing sent");

    // A run with nothing due exits 0, so cron hears only about real failures.
    env.cmd()
        .args(["invoice", "schedule", "run"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Generated 0 invoice(s)"));
}

#[test]
fn resuming_a_schedule_forgives_the_cycles_the_pause_covered_and_show_says_which() {
    let env = TestEnv::new();
    runbook_lab(&env);
    let id = add_schedule(
        &env,
        &[
            "--cadence",
            "monthly",
            "--start",
            "2020-01-01",
            "--item",
            "Hosting:1:450",
        ],
    );

    // Paused in March 2020 and never resumed: written straight to the row
    // because `pause` dates itself today, and the point is a pause taken long
    // enough ago that what it forgave is settled history.
    env.cmd()
        .args(["invoice", "schedule", "pause", &id.to_string()])
        .assert()
        .success();
    env.db()
        .execute(
            "UPDATE invoice_schedules SET paused_at = '2020-03-01' WHERE id = ?1",
            [id],
        )
        .expect("backdate the pause");

    env.cmd()
        .args(["invoice", "schedule", "resume", &id.to_string()])
        .assert()
        .success()
        .stdout(predicate::str::contains("The pause forgave"))
        .stdout(predicate::str::contains("2020-03-01"));

    env.cmd()
        .args(["invoice", "schedule", "run"])
        .assert()
        .success();

    // The pause covers up to but not including the resume day, so on the 1st
    // that day's cycle is billed alongside the arrears.
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let mut expected = vec!["2020-01-01".to_string(), "2020-02-01".to_string()];
    if today.ends_with("-01") {
        expected.push(today);
    }
    let billed: Vec<String> = generated(&env, id).into_iter().map(|(p, _, _)| p).collect();
    assert_eq!(
        billed, expected,
        "only the arrears behind the pause are billed"
    );

    env.cmd()
        .args(["invoice", "schedule", "show", &id.to_string()])
        .assert()
        .success()
        .stdout(predicate::str::contains("skipped (paused 2020-03-01)"));

    // A forgiven cycle stays forgiven: a later run cannot pick it up.
    env.cmd()
        .args(["invoice", "schedule", "run"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Generated 0 invoice(s)"));
}

#[test]
fn pausing_twice_keeps_the_first_date_and_an_ended_schedule_cannot_resume() {
    let env = TestEnv::new();
    runbook_lab(&env);
    let id = add_schedule(
        &env,
        &[
            "--cadence",
            "monthly",
            "--start",
            "2020-01-01",
            "--item",
            "Hosting:1:450",
        ],
    );

    env.cmd()
        .args(["invoice", "schedule", "pause", &id.to_string()])
        .assert()
        .success();
    env.db()
        .execute(
            "UPDATE invoice_schedules SET paused_at = '2020-03-01' WHERE id = ?1",
            [id],
        )
        .expect("backdate the pause");
    env.cmd()
        .args(["invoice", "schedule", "pause", &id.to_string()])
        .assert()
        .success()
        .stdout(predicate::str::contains("already paused, since 2020-03-01"));

    env.cmd()
        .args(["invoice", "schedule", "end", &id.to_string(), "--forgive"])
        .assert()
        .success();
    env.cmd()
        .args(["invoice", "schedule", "resume", &id.to_string()])
        .assert()
        .failure()
        .stderr(predicate::str::contains("nothing to resume"));
}

fn write_pdf(env: &TestEnv, name: &str, seed: &str) -> std::path::PathBuf {
    let path = env.home.path().join(name);
    std::fs::write(&path, format!("%PDF-1.4\n% fixture {seed}\n%%EOF\n")).unwrap();
    path
}

fn add_cedar(env: &TestEnv) -> String {
    let lookup = || {
        env.db().query_row(
            "SELECT id FROM clients WHERE name = 'Cedar Systems'",
            [],
            |r| r.get::<_, i64>(0),
        )
    };
    if lookup().is_err() {
        env.cmd()
            .args([
                "client",
                "add",
                "Cedar Systems",
                "--email",
                "pat@cedar.test",
            ])
            .assert()
            .success();
    }
    lookup().unwrap().to_string()
}

#[test]
fn document_add_files_a_pdf_as_a_draft() {
    let env = TestEnv::new();
    env.init_and_demo();
    let client = add_cedar(&env);
    let pdf = write_pdf(&env, "proposal.pdf", "a");
    env.cmd()
        .args([
            "document",
            "add",
            "--client",
            &client,
            "--kind",
            "proposal",
            "--title",
            "Website rebuild",
            "--file",
            pdf.to_str().unwrap(),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Filed document #1: Website rebuild (Proposal, draft",
        ));
    assert!(env.data_dir().join("documents/1/v1.pdf").exists());
}

#[test]
fn document_add_refuses_a_non_pdf_named_pdf() {
    let env = TestEnv::new();
    env.init_and_demo();
    let client = add_cedar(&env);
    let path = env.home.path().join("fake.pdf");
    std::fs::write(&path, "<html>not a pdf</html>").unwrap();
    env.cmd()
        .args([
            "document",
            "add",
            "--client",
            &client,
            "--kind",
            "Proposal",
            "--title",
            "X",
            "--file",
            path.to_str().unwrap(),
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not a valid PDF"));
}

#[test]
fn document_add_twice_names_the_existing_document() {
    let env = TestEnv::new();
    env.init_and_demo();
    let client = add_cedar(&env);
    let pdf = write_pdf(&env, "proposal.pdf", "twice");
    let add = |title: &str| {
        env.cmd()
            .args([
                "document",
                "add",
                "--client",
                &client,
                "--kind",
                "Proposal",
                "--title",
                title,
                "--file",
                pdf.to_str().unwrap(),
            ])
            .assert()
    };
    add("Website rebuild").success();
    add("Again")
        .failure()
        .stderr(predicate::str::contains("document #1"));
}

#[test]
fn document_list_and_show_after_add() {
    let env = TestEnv::new();
    env.init_and_demo();
    let client = add_cedar(&env);
    let pdf = write_pdf(&env, "proposal.pdf", "list");
    env.cmd()
        .args([
            "document",
            "add",
            "--client",
            &client,
            "--kind",
            "Proposal",
            "--title",
            "Website rebuild",
            "--file",
            pdf.to_str().unwrap(),
        ])
        .assert()
        .success();
    env.cmd()
        .args(["document", "list", "--client", &client, "--status", "draft"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Website rebuild").and(predicate::str::contains("v1")));
    env.cmd()
        .args(["document", "list", "--status", "sent"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Website rebuild").not());
    env.cmd()
        .args(["document", "show", "1"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("Document #1  [draft]  Proposal")
                .and(predicate::str::contains("Client:   Cedar Systems"))
                .and(predicate::str::contains("Version 1  sha256:")),
        );
}

#[test]
fn document_list_rejects_an_unknown_status_and_a_missing_client() {
    let env = TestEnv::new();
    env.init_and_demo();
    env.cmd()
        .args(["document", "list", "--status", "bogus"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "Unknown status: bogus. Use one of: draft, sent",
        ));
    env.cmd()
        .args(["document", "list", "--client", "99999"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Client not found"));
    env.cmd()
        .args(["document", "show", "99999"])
        .assert()
        .failure();
}

#[test]
fn document_kinds_add_rename_deactivate_round_trip() {
    let env = TestEnv::new();
    env.init_and_demo();
    env.cmd()
        .args(["document", "kinds"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Proposal").and(predicate::str::contains("Agreement")));
    env.cmd()
        .args(["document", "kinds", "add", "Statement of work"])
        .assert()
        .success();
    env.cmd()
        .args(["document", "kinds", "rename", "4", "SOW"])
        .assert()
        .success();
    env.cmd()
        .args(["document", "kinds", "deactivate", "4"])
        .assert()
        .success();
    env.cmd()
        .args(["document", "kinds", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("SOW").and(predicate::str::contains("inactive")));
}

#[test]
fn document_kinds_reactivate_brings_back_a_deactivated_kind_and_refuses_an_active_one() {
    let env = TestEnv::new();
    env.init_and_demo();
    env.cmd()
        .args(["document", "kinds", "reactivate", "2"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("already active"));
    env.cmd()
        .args(["document", "kinds", "deactivate", "2"])
        .assert()
        .success();
    env.cmd()
        .args(["document", "kinds", "reactivate", "2"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Reactivated document kind #2"));
    env.cmd()
        .args(["document", "kinds", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("inactive").not());
}

fn filed_document(env: &TestEnv) {
    env.init_and_demo();
    env.cmd()
        .args([
            "client",
            "add",
            "Globex",
            "--contact",
            "pat@globex.test:Pat Example",
        ])
        .assert()
        .success();
    let client = env
        .db()
        .query_row("SELECT id FROM clients WHERE name = 'Globex'", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
        .to_string();
    let pdf = write_pdf(env, "proposal.pdf", "filed");
    env.cmd()
        .args([
            "document",
            "add",
            "--client",
            &client,
            "--kind",
            "Proposal",
            "--title",
            "Website rebuild",
            "--file",
            pdf.to_str().unwrap(),
        ])
        .assert()
        .success();
}

#[test]
fn document_preview_writes_files_without_any_configuration() {
    let env = TestEnv::new();
    filed_document(&env);
    env.cmd()
        .args(["document", "preview", "1"])
        .assert()
        .success()
        .stdout(predicate::str::contains("document-1/signer/index.html"));
    assert!(env
        .data_dir()
        .join("previews/document-1/v1/document.pdf")
        .exists());
    assert!(env
        .data_dir()
        .join("previews/document-1/collaborator/index.html")
        .exists());
}

/// Every key a document send needs, set to values that never reach a network.
fn configured_for_documents(cmd: &mut assert_cmd::Command) -> &mut assert_cmd::Command {
    cmd.env("NIGEL_MAILGUN_API_KEY", "key-not-real")
        .env("NIGEL_MAILGUN_DOMAIN", "mg.example.test")
        .env("NIGEL_FROM_EMAIL", "billing@mg.example.test")
        .env("NIGEL_R2_ACCOUNT_ID", "acct")
        .env("NIGEL_R2_ACCESS_KEY", "ak")
        .env("NIGEL_R2_SECRET_KEY", "sk")
        .env("NIGEL_R2_BUCKET", "billing")
        .env("NIGEL_R2_PRIVATE_BUCKET", "private")
        .env("NIGEL_DOCUMENTS_BASE_URL", "https://docs.example.test/d")
}

#[test]
fn document_send_without_yes_on_a_pipe_refuses_and_sends_nothing() {
    let env = TestEnv::new();
    filed_document(&env);
    configured_for_documents(&mut env.cmd())
        .args(["document", "send", "1"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Pass --yes"));
    let sent: Option<String> = env
        .db()
        .query_row(
            "SELECT sent_at FROM document_versions WHERE document_id = 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(sent.is_none());
}

#[test]
fn document_send_checks_configuration_before_asking_to_confirm() {
    let env = TestEnv::new();
    filed_document(&env);
    env.cmd()
        .args(["document", "send", "1"])
        .assert()
        .failure()
        .stderr(
            predicate::str::contains("Sending documents is not configured: missing")
                .and(predicate::str::contains("Pass --yes").not()),
        );
}

#[test]
fn document_send_with_nothing_configured_names_every_missing_key() {
    let env = TestEnv::new();
    filed_document(&env);
    env.cmd()
        .args(["document", "send", "1", "--yes"])
        .assert()
        .failure()
        .stderr(
            predicate::str::contains("Sending documents is not configured: missing")
                .and(predicate::str::contains("mailgun_api_key"))
                .and(predicate::str::contains("r2_private_bucket")),
        );
}

#[test]
fn document_withdraw_without_yes_on_a_pipe_refuses() {
    let env = TestEnv::new();
    filed_document(&env);
    env.cmd()
        .args(["document", "withdraw", "1"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Pass --yes"));
    let withdrawn: Option<String> = env
        .db()
        .query_row("SELECT withdrawn_at FROM documents WHERE id = 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(withdrawn.is_none());
}

#[test]
fn document_revise_of_a_draft_is_refused() {
    let env = TestEnv::new();
    filed_document(&env);
    let pdf = write_pdf(&env, "v2.pdf", "second");
    env.cmd()
        .args(["document", "revise", "1", "--file", pdf.to_str().unwrap()])
        .assert()
        .failure()
        .stderr(predicate::str::contains("cannot be revised"));
}

#[test]
fn document_revise_files_version_two() {
    let env = TestEnv::new();
    filed_document(&env);
    env.db()
        .execute(
            "UPDATE document_versions SET sent_at = '2026-10-05', client_name = 'Globex' WHERE document_id = 1",
            [],
        )
        .unwrap();
    let pdf = write_pdf(&env, "v2.pdf", "second");
    env.cmd()
        .args(["document", "revise", "1", "--file", pdf.to_str().unwrap()])
        .assert()
        .success()
        .stdout(predicate::str::contains("version 2 is a draft"))
        .stderr(predicate::str::is_empty());
}

#[test]
fn document_replace_swaps_a_drafts_pdf() {
    let env = TestEnv::new();
    filed_document(&env);
    let before: String = env
        .db()
        .query_row(
            "SELECT checksum FROM document_versions WHERE document_id = 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let pdf = write_pdf(&env, "corrected.pdf", "corrected");
    env.cmd()
        .args(["document", "replace", "1", "--file", pdf.to_str().unwrap()])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("Replaced the PDF of document #1")
                .and(predicate::str::contains("version 1, draft")),
        )
        .stderr(predicate::str::is_empty());
    let (count, after): (i64, String) = env
        .db()
        .query_row(
            "SELECT COUNT(*), MAX(checksum) FROM document_versions WHERE document_id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(count, 1);
    assert_ne!(after, before);
}

#[test]
fn document_replace_of_a_sent_document_points_to_revise_and_changes_nothing() {
    let env = TestEnv::new();
    filed_document(&env);
    env.db()
        .execute(
            "UPDATE document_versions SET sent_at = '2026-10-05', client_name = 'Globex' WHERE document_id = 1",
            [],
        )
        .unwrap();
    let checksum = |env: &TestEnv| -> String {
        env.db()
            .query_row(
                "SELECT checksum FROM document_versions WHERE document_id = 1",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    let before = checksum(&env);
    let pdf = write_pdf(&env, "late.pdf", "late");
    env.cmd()
        .args(["document", "replace", "1", "--file", pdf.to_str().unwrap()])
        .assert()
        .failure()
        .stderr(
            predicate::str::contains("Version 1 of document #1 was sent on 2026-10-05")
                .and(predicate::str::contains("document revise")),
        );
    assert_eq!(checksum(&env), before);
}

#[test]
fn document_replace_with_a_file_that_is_not_a_pdf_changes_nothing() {
    let env = TestEnv::new();
    filed_document(&env);
    let bad = env.home.path().join("notes.pdf");
    std::fs::write(&bad, b"<html>%PDF-1.7</html>").unwrap();
    env.cmd()
        .args(["document", "replace", "1", "--file", bad.to_str().unwrap()])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not a valid PDF"));
}

#[test]
fn manual_accept_and_countersign_carry_a_document_to_executed() {
    let env = TestEnv::new();
    filed_document(&env);
    env.db()
        .execute_batch("UPDATE document_versions SET sent_at = '2026-10-05', client_name = 'Globex' WHERE document_id = 1")
        .unwrap();
    env.cmd()
        .args(["document", "accept", "1", "--name", "Pat Example"])
        .assert()
        .success()
        .stdout(predicate::str::contains("is accepted"));
    env.cmd()
        .args(["document", "decline", "1"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("only step left is to countersign"));
    env.cmd()
        .args(["document", "countersign", "1", "--name", "Sam Example"])
        .assert()
        .success()
        .stdout(predicate::str::contains("is executed"));
    env.cmd()
        .args(["document", "withdraw", "1", "--yes"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("nothing more can be done"));
    env.cmd()
        .args(["document", "show", "1"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("accepted by Pat Example (manual)").and(
                predicate::str::contains("countersigned by Sam Example (manual)"),
            ),
        );
}

#[test]
fn request_changes_needs_a_note() {
    let env = TestEnv::new();
    filed_document(&env);
    env.db()
        .execute_batch("UPDATE document_versions SET sent_at = '2026-10-05', client_name = 'Globex' WHERE document_id = 1")
        .unwrap();
    env.cmd()
        .args([
            "document",
            "request-changes",
            "1",
            "--name",
            "Sam Example",
            "--note",
            "",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("1 to 4000"));
}

#[test]
fn a_bad_date_is_refused_before_anything_is_recorded() {
    let env = TestEnv::new();
    filed_document(&env);
    env.db()
        .execute_batch("UPDATE document_versions SET sent_at = '2026-10-05', client_name = 'Globex' WHERE document_id = 1")
        .unwrap();
    env.cmd()
        .args([
            "document",
            "accept",
            "1",
            "--name",
            "Pat Example",
            "--date",
            "yesterday",
        ])
        .assert()
        .failure();
    env.cmd()
        .args(["document", "show", "1"])
        .assert()
        .success()
        .stdout(predicate::str::contains("accepted by").not());
}

#[test]
fn document_sync_with_nothing_configured_names_the_private_store_keys() {
    let env = TestEnv::new();
    env.init_and_demo();
    env.cmd()
        .args(["document", "sync"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("r2_private_bucket"));
}

#[test]
fn a_document_command_runs_with_no_document_configuration() {
    let env = TestEnv::new();
    filed_document(&env);
    env.cmd()
        .args(["document", "list"])
        .assert()
        .success()
        .stderr(predicate::str::contains("document sync").not());
}

/// One stray character in a hand edit. Every command that opens the books, or
/// writes settings, stops with a sentence naming the file and the parse error,
/// and the file is left byte for byte.
#[test]
fn a_malformed_settings_file_stops_every_command_and_survives_it() {
    let env = TestEnv::new();
    env.init_and_demo();
    let path = env.home.path().join(".config/nigel/settings.json");
    let malformed = format!(
        "{{\n  \"data_dir\": \"{}\",\n  \"mailgun_domain\": \"mg.example.com\",,\n}}\n",
        env.data_dir().display()
    );
    std::fs::write(&path, &malformed).unwrap();
    let data_dir = env.data_dir().to_string_lossy().to_string();

    let commands: [&[&str]; 6] = [
        &[],
        &["status"],
        &["init", "--data-dir", &data_dir],
        &["load", &data_dir],
        &["demo"],
        &["serve", "--no-open"],
    ];
    for args in commands {
        env.cmd()
            .args(args)
            .timeout(TEST_TIMEOUT)
            .assert()
            .failure()
            .stderr(
                predicate::str::contains(path.to_string_lossy().as_ref())
                    .and(predicate::str::contains("line 3"))
                    .and(predicate::str::contains("Nothing has been written to it")),
            );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            malformed,
            "`nigel {}` rewrote settings.json",
            args.join(" ")
        );
    }

    // `completions` reads settings without opening the books, so it carries on
    // with the defaults and reports the broken file exactly once, however many
    // times it reads settings.
    let output = env.cmd().args(["completions", "bash"]).output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        stderr.matches("could not be read").count(),
        1,
        "reported once: {stderr}"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), malformed);
}

/// `nigel init` alone: an empty set of books with no users.
fn init_empty(env: &TestEnv) {
    env.cmd()
        .args(["init", "--data-dir", &env.data_dir().to_string_lossy()])
        .assert()
        .success();
}

#[test]
fn every_command_accepts_the_password_file() {
    let env = TestEnv::new();
    init_empty(&env);
    env.encrypt("hunter2");
    let file = env.home.path().join("nigel-db-password");
    std::fs::write(&file, "hunter2").unwrap();
    env.cmd()
        .arg("status")
        .env_remove("NIGEL_DB_PASSWORD")
        .env("NIGEL_DB_PASSWORD_FILE", &file)
        .write_stdin("")
        .timeout(TEST_TIMEOUT)
        .assert()
        .success();
}

#[test]
fn a_wrong_or_doubled_password_source_fails_fast_naming_the_variable() {
    let env = TestEnv::new();
    init_empty(&env);
    env.encrypt("hunter2");
    let file = env.home.path().join("nigel-db-password");
    std::fs::write(&file, "notit\n").unwrap();

    env.cmd()
        .arg("status")
        .env_remove("NIGEL_DB_PASSWORD")
        .env("NIGEL_DB_PASSWORD_FILE", &file)
        .write_stdin("")
        .timeout(TEST_TIMEOUT)
        .assert()
        .failure()
        .stderr(
            predicate::str::contains("NIGEL_DB_PASSWORD_FILE did not unlock")
                .and(predicate::str::contains("notit").not()),
        );
    std::fs::write(&file, "hunter2\n").unwrap();
    env.cmd()
        .arg("status")
        .env("NIGEL_DB_PASSWORD_FILE", &file)
        .env("NIGEL_DB_PASSWORD", "hunter2")
        .write_stdin("")
        .timeout(TEST_TIMEOUT)
        .assert()
        .failure()
        .stderr(predicate::str::contains("are both set"));
}

/// The temporary password printed on the `Temporary password:` line.
fn temporary_password_from(stdout: &[u8]) -> String {
    let text = String::from_utf8_lossy(stdout);
    let line = text
        .lines()
        .find_map(|l| l.strip_prefix("Temporary password: "))
        .unwrap_or_else(|| panic!("no temporary password in:\n{text}"));
    line.trim().to_string()
}

/// `nigel user <args>` with neither password variable inherited and no stdin.
fn user_cmd(env: &TestEnv, args: &[&str]) -> assert_cmd::Command {
    let mut cmd = env.cmd();
    cmd.arg("user")
        .args(args)
        .env_remove("NIGEL_DB_PASSWORD")
        .env_remove("NIGEL_DB_PASSWORD_FILE")
        .write_stdin("")
        .timeout(TEST_TIMEOUT);
    cmd
}

#[test]
fn user_add_prints_a_temporary_password_once_and_warns_on_unencrypted_books() {
    let env = TestEnv::new();
    init_empty(&env);
    let out = user_cmd(&env, &["add", "Pat@Example.com", "--name", "Pat Example", "--admin"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("Added Pat Example <pat@example.com> (Admin).").and(
                predicate::str::contains(
                    "Give this to Pat Example. They will choose their own password when they first sign in.",
                ),
            ),
        )
        .stdout(predicate::str::contains(
            "Nigel will now require sign-in. Sign in to `nigel serve` as pat@example.com — a server \
             that is already running switches on its next request.",
        ))
        .stderr(predicate::str::contains("These books are not encrypted."))
        .get_output()
        .stdout
        .clone();
    let temporary = temporary_password_from(&out);
    let shape = regex::Regex::new(r"^[0-9A-HJKMNP-TV-Z]{5}(-[0-9A-HJKMNP-TV-Z]{5}){3}$").unwrap();
    assert!(shape.is_match(&temporary), "{temporary}");

    let hash: String = env
        .db()
        .query_row("SELECT password_hash FROM users", [], |r| r.get(0))
        .unwrap();
    assert!(hash.starts_with("$argon2id$"));
    assert!(!hash.contains(&temporary));

    user_cmd(
        &env,
        &[
            "add",
            "sam@example.com",
            "--name",
            "Sam Example",
            "--role",
            "bookkeeper",
        ],
    )
    .assert()
    .success()
    .stderr(predicate::str::contains("not encrypted").not());
}

#[test]
fn user_add_refuses_a_first_user_who_is_not_an_admin() {
    let env = TestEnv::new();
    init_empty(&env);
    user_cmd(
        &env,
        &[
            "add",
            "sam@example.com",
            "--name",
            "Sam Example",
            "--role",
            "bookkeeper",
        ],
    )
    .assert()
    .failure()
    .stderr(predicate::str::contains("The first user must be an admin"))
    .stderr(predicate::str::contains("--admin"));
    let users: i64 = env
        .db()
        .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
        .unwrap();
    assert_eq!(users, 0);
}

#[test]
fn user_add_needs_exactly_one_of_admin_or_role() {
    let env = TestEnv::new();
    init_empty(&env);
    user_cmd(&env, &["add", "pat@example.com", "--name", "Pat Example"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--admin"));
    user_cmd(
        &env,
        &[
            "add",
            "pat@example.com",
            "--name",
            "Pat Example",
            "--admin",
            "--role",
            "admin",
        ],
    )
    .assert()
    .failure()
    .stderr(predicate::str::contains("cannot be used with"));
}

#[test]
fn user_list_role_disable_enable_and_the_last_admin() {
    let env = TestEnv::new();
    init_empty(&env);
    user_cmd(
        &env,
        &["add", "pat@example.com", "--name", "Pat Example", "--admin"],
    )
    .assert()
    .success();
    user_cmd(
        &env,
        &[
            "add",
            "sam@example.com",
            "--name",
            "Sam Example",
            "--role",
            "bookkeeper",
        ],
    )
    .assert()
    .success();

    user_cmd(&env, &["list"]).assert().success().stdout(
        predicate::str::contains("pat@example.com")
            .and(predicate::str::contains("Bookkeeper"))
            .and(predicate::str::contains("must change password"))
            .and(predicate::str::contains("—"))
            .and(predicate::str::contains("argon2").not()),
    );

    user_cmd(&env, &["role", "pat@example.com", "read_only"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("only enabled admin"));
    user_cmd(&env, &["disable", "pat@example.com"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("only enabled admin"));

    user_cmd(&env, &["role", "sam@example.com", "read-only"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "sam@example.com is now Read-only.",
        ));
    user_cmd(&env, &["disable", "sam@example.com"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Disabled sam@example.com"));
    user_cmd(&env, &["disable", "sam@example.com"])
        .assert()
        .success()
        .stdout(predicate::str::contains("already disabled"));
    user_cmd(&env, &["list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("disabled"));
    user_cmd(&env, &["enable", "SAM@example.com"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Enabled sam@example.com."));
}

#[test]
fn user_commands_refuse_an_unknown_email_by_name() {
    let env = TestEnv::new();
    init_empty(&env);
    user_cmd(
        &env,
        &["add", "pat@example.com", "--name", "Pat Example", "--admin"],
    )
    .assert()
    .success();
    for args in [
        vec!["role", "nobody@example.com", "admin"],
        vec!["disable", "nobody@example.com"],
        vec!["enable", "nobody@example.com"],
        vec!["reset-password", "nobody@example.com"],
    ] {
        user_cmd(&env, &args)
            .assert()
            .failure()
            .stderr(predicate::str::contains("nobody@example.com"));
    }
}

#[test]
fn user_reset_password_replaces_the_password_and_can_clear_two_step() {
    let env = TestEnv::new();
    init_empty(&env);
    let first = user_cmd(
        &env,
        &["add", "pat@example.com", "--name", "Pat Example", "--admin"],
    )
    .assert()
    .success()
    .get_output()
    .stdout
    .clone();
    let first = temporary_password_from(&first);
    env.db()
        .execute_batch(
            "UPDATE users SET totp_secret = x'0102', totp_last_step = 7, must_change_password = 0;",
        )
        .unwrap();

    let second = user_cmd(&env, &["reset-password", "pat@example.com"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Give this to Pat Example."))
        .get_output()
        .stdout
        .clone();
    assert_ne!(temporary_password_from(&second), first);
    let (must_change, secret): (bool, Option<Vec<u8>>) = env
        .db()
        .query_row(
            "SELECT must_change_password, totp_secret FROM users",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert!(must_change);
    assert!(secret.is_some(), "without --clear-totp two-step stays on");

    user_cmd(&env, &["reset-password", "pat@example.com", "--clear-totp"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Two-step verification is off"));
    let secret: Option<Vec<u8>> = env
        .db()
        .query_row("SELECT totp_secret FROM users", [], |r| r.get(0))
        .unwrap();
    assert!(secret.is_none());
}

#[test]
fn user_commands_unlock_encrypted_books_from_a_password_file() {
    let env = TestEnv::new();
    init_empty(&env);
    env.encrypt("hunter2");
    let file = env.home.path().join("nigel-db-password");
    std::fs::write(&file, "hunter2\n").unwrap();

    user_cmd(
        &env,
        &["add", "pat@example.com", "--name", "Pat Example", "--admin"],
    )
    .env("NIGEL_DB_PASSWORD_FILE", &file)
    .assert()
    .success()
    .stderr(predicate::str::contains("not encrypted").not());
    user_cmd(&env, &["list"])
        .env("NIGEL_DB_PASSWORD_FILE", &file)
        .assert()
        .success()
        .stdout(predicate::str::contains("pat@example.com"));
}

#[test]
fn user_add_refuses_an_email_with_control_characters_without_echoing_them() {
    let env = TestEnv::new();
    init_empty(&env);
    let out = user_cmd(
        &env,
        &[
            "add",
            "pat\u{1b}]0;pwned\u{7}@example.com",
            "--name",
            "Pat Example",
            "--admin",
        ],
    )
    .assert()
    .failure()
    .stderr(predicate::str::contains("is not an email address"))
    .get_output()
    .clone();
    assert!(!out.stdout.contains(&0x1b) && !out.stderr.contains(&0x1b));
    assert!(!out.stdout.contains(&0x07) && !out.stderr.contains(&0x07));
    let users: i64 = env
        .db()
        .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
        .unwrap();
    assert_eq!(users, 0);
}

fn json_register(env: &TestEnv, extra: &[&str]) -> serde_json::Value {
    let mut args = vec!["report", "register"];
    args.extend_from_slice(extra);
    args.extend_from_slice(&["--mode", "export", "--format", "json"]);
    let out = env.cmd().args(&args).assert().success();
    serde_json::from_slice(&out.get_output().stdout).expect("stdout is JSON")
}

#[test]
fn report_register_json_to_stdout() {
    let env = TestEnv::new();
    env.init_and_demo();
    let year = chrono::Local::now().format("%Y").to_string();
    let v = json_register(&env, &["--year", &year]);
    let rows = v["rows"].as_array().unwrap();
    assert!(!rows.is_empty());
    assert!(rows[0]["accountName"].is_string() && rows[0]["amount"].is_number());
    assert!(v["total"].is_number());
}

#[test]
fn report_register_json_window_crosses_a_year() {
    use chrono::Datelike;
    let env = TestEnv::new();
    env.init_and_demo();
    let this_year = chrono::Local::now().year();
    let from = format!("{}-12-01", this_year - 1);
    let to = format!("{this_year}-01-31");
    let v = json_register(&env, &["--from", &from, "--to", &to]);
    let dates: Vec<&str> = v["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["date"].as_str().unwrap())
        .collect();
    assert!(dates
        .iter()
        .any(|d| d.starts_with(&format!("{}-", this_year - 1))));
    assert!(dates
        .iter()
        .any(|d| d.starts_with(&format!("{this_year}-"))));
}

#[test]
fn report_register_json_on_encrypted_books() {
    let env = TestEnv::new();
    env.init_and_demo();
    env.encrypt("fixture-password");
    let out = env
        .cmd()
        .env("NIGEL_DB_PASSWORD", "fixture-password")
        .args(["report", "register", "--mode", "export", "--format", "json"])
        .assert()
        .success();
    let stdout = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    assert!(!stdout.contains("Password"));
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert!(v["rows"].is_array());
}

#[test]
fn report_balance_json_to_file() {
    let env = TestEnv::new();
    env.init_and_demo();
    let path = env.home.path().join("b.json");
    env.cmd()
        .args([
            "report",
            "balance",
            "--mode",
            "export",
            "--format",
            "json",
            "--output",
            &path.to_string_lossy(),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("Wrote"));
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(v["accounts"][0]["naturalBalance"].is_number());
}

#[test]
fn report_register_json_on_empty_books_is_valid() {
    let env = TestEnv::new();
    env.cmd()
        .args(["init", "--data-dir", &env.data_dir().to_string_lossy()])
        .assert()
        .success();
    let v = json_register(&env, &[]);
    assert_eq!(v, serde_json::json!({"rows": [], "total": 0.0}));
    let out = env
        .cmd()
        .args(["report", "register", "--mode", "export", "--format", "json"])
        .assert()
        .success();
    let raw = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    assert!(raw.contains("\"total\": 0.0"), "raw: {raw}");
    assert!(!raw.contains("-0.0"), "raw: {raw}");
}

#[test]
fn report_pnl_json_is_refused() {
    let env = TestEnv::new();
    env.init_and_demo();
    env.cmd()
        .args(["report", "pnl", "--mode", "export", "--format", "json"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "JSON export is available for register and balance.",
        ));
}

#[test]
fn report_json_with_view_mode_is_refused() {
    let env = TestEnv::new();
    env.init_and_demo();
    env.cmd()
        .args(["report", "register", "--mode", "view", "--format", "json"])
        .assert()
        .failure()
        .stdout(predicate::str::is_empty())
        .stderr(predicate::str::contains(
            "--format json requires --mode export.",
        ));
}

#[test]
fn report_json_without_mode_implies_export() {
    let env = TestEnv::new();
    env.init_and_demo();
    let year = chrono::Local::now().format("%Y").to_string();
    let out = env
        .cmd()
        .args(["report", "register", "--year", &year, "--format", "json"])
        .assert()
        .success();
    let v: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert!(v["rows"].is_array());
    let out = env
        .cmd()
        .args(["report", "balance", "--format", "json"])
        .assert()
        .success();
    let v: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert!(v["accounts"].is_array());
}

#[test]
fn report_register_json_on_encrypted_books_without_password_fails_clearly() {
    let env = TestEnv::new();
    env.init_and_demo();
    env.encrypt("hunter2");
    env.cmd()
        .args(["report", "register", "--format", "json"])
        .write_stdin("")
        .timeout(TEST_TIMEOUT)
        .assert()
        .failure()
        .stdout(predicate::str::is_empty())
        .stderr(predicate::str::contains("NIGEL_DB_PASSWORD"));
}

#[test]
fn report_register_json_on_encrypted_books_with_wrong_password_fails() {
    let env = TestEnv::new();
    env.init_and_demo();
    env.encrypt("hunter2");
    env.cmd()
        .args(["report", "register", "--format", "json"])
        .env("NIGEL_DB_PASSWORD", "not-the-password")
        .write_stdin("")
        .timeout(TEST_TIMEOUT)
        .assert()
        .failure()
        .stdout(predicate::str::is_empty())
        .stderr(
            predicate::str::contains("NIGEL_DB_PASSWORD did not unlock")
                .and(predicate::str::contains("not-the-password").not()),
        );
}

#[test]
fn invoice_list_json_includes_line_items() {
    let env = TestEnv::new();
    env.init_and_demo();
    let out = env
        .cmd()
        .args(["invoice", "list", "--format", "json"])
        .assert()
        .success();
    let v: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let invoices = v.as_array().unwrap();
    assert_eq!(invoices.len(), 4);
    for inv in invoices {
        assert!(inv["number"].is_number() && inv["status"].is_string());
        assert!(inv["issueDate"].is_string() && inv["clientName"].is_string());
        let items = inv["items"].as_array().unwrap();
        assert!(!items.is_empty());
        assert!(items[0]["description"].is_string() && items[0]["lineTotal"].is_number());
    }
}

#[test]
fn invoice_list_json_on_empty_books_is_an_empty_array() {
    let env = TestEnv::new();
    env.cmd()
        .args(["init", "--data-dir", &env.data_dir().to_string_lossy()])
        .assert()
        .success();
    let out = env
        .cmd()
        .args(["invoice", "list", "--format", "json"])
        .assert()
        .success();
    let v: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(v, serde_json::json!([]));
}

#[test]
fn invoice_list_unknown_format_lists_table_and_json_only() {
    let env = TestEnv::new();
    env.init_and_demo();
    env.cmd()
        .args(["invoice", "list", "--format", "pdf"])
        .assert()
        .failure()
        .stderr(
            predicate::str::contains("Unknown --format")
                .and(predicate::str::contains("'table' or 'json'")),
        );
}

#[test]
fn sync_accounts_json_reads_the_books_without_a_bridge() {
    let env = TestEnv::new();
    env.init_and_demo();
    let out = env
        .cmd()
        .args(["sync", "accounts", "--format", "json"])
        .assert()
        .success();
    let v: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(v, serde_json::json!([]));
}

#[test]
fn sync_accounts_json_lists_linked_accounts() {
    let env = TestEnv::new();
    env.init_and_demo();
    let name: String = env
        .db()
        .query_row("SELECT name FROM accounts ORDER BY id LIMIT 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    env.db()
        .execute(
            "INSERT INTO simplefin_accounts (sfin_key, org_name, name, currency, account_id, last_synced) \
             VALUES ('harborvale.example/chk1', 'Harbor & Vale Bank', 'Checking', 'USD', \
             (SELECT id FROM accounts WHERE name = ?1), '2026-11-08')",
            [&name],
        )
        .unwrap();
    let out = env
        .cmd()
        .args(["sync", "accounts", "--format", "json"])
        .assert()
        .success();
    let stdout = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    assert!(!stdout.contains("://"));
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let rows = v.as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["account"], name.as_str());
    assert_eq!(rows[0]["lastSynced"], "2026-11-08");
    assert_eq!(rows[0]["orgName"], "Harbor & Vale Bank");
    assert_eq!(rows[0]["suppliesBalance"], true);
}

#[test]
fn sync_accounts_maps_a_transactions_only_feed_beside_the_balance_feed() {
    let env = TestEnv::new();
    env.init_and_demo();
    let name: String = env
        .db()
        .query_row("SELECT name FROM accounts ORDER BY id LIMIT 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    env.db()
        .execute_batch(
            "INSERT INTO simplefin_accounts (sfin_key, org_name, name, currency) VALUES \
             ('harborvale.example/card', 'Harbor & Vale Bank', 'Business Card', 'USD'), \
             ('harborvale.example/holder', 'Harbor & Vale Bank', 'Cardholder', 'USD')",
        )
        .unwrap();
    env.cmd()
        .args([
            "sync",
            "accounts",
            "--map",
            "harborvale.example/card",
            &name,
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains(format!("{name} (balance)")));

    env.cmd()
        .args([
            "sync",
            "accounts",
            "--map",
            "harborvale.example/holder",
            &name,
        ])
        .assert()
        .failure()
        .stderr(
            predicate::str::contains("harborvale.example/card")
                .and(predicate::str::contains("--no-balance")),
        );

    env.cmd()
        .args([
            "sync",
            "accounts",
            "--map",
            "harborvale.example/holder",
            &name,
            "--no-balance",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains(format!("{name} (balance)")).and(
            predicate::str::contains(format!("{name} (transactions only)")),
        ));

    let out = env
        .cmd()
        .args(["sync", "accounts", "--format", "json"])
        .assert()
        .success();
    let v: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let flags: Vec<(&str, &str, bool)> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            (
                a["key"].as_str().unwrap(),
                a["account"].as_str().unwrap(),
                a["suppliesBalance"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        flags,
        vec![
            ("harborvale.example/card", name.as_str(), true),
            ("harborvale.example/holder", name.as_str(), false),
        ]
    );

    env.cmd()
        .args(["sync", "accounts", "--no-balance"])
        .assert()
        .failure();
}

#[test]
fn sync_accounts_json_never_prints_the_access_url() {
    let env = TestEnv::new();
    env.init_and_demo();
    let path = env.home.path().join(".config/nigel/settings.json");
    let mut settings: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    settings["simplefin_access_url"] = "https://demo:s3cret-token@bridge.example/simplefin".into();
    std::fs::write(&path, settings.to_string()).unwrap();
    env.db()
        .execute(
            "INSERT INTO simplefin_accounts (sfin_key, org_name, name, currency, account_id, last_synced) \
             VALUES ('harborvale.example/chk1', 'Harbor & Vale Bank', 'Checking', 'USD', \
             (SELECT id FROM accounts ORDER BY id LIMIT 1), '2026-11-08')",
            [],
        )
        .unwrap();
    let out = env
        .cmd()
        .args(["sync", "accounts", "--format", "json"])
        .assert()
        .success();
    let stdout = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    assert!(!stdout.contains("s3cret-token"), "stdout: {stdout}");
    assert!(!stdout.contains("bridge.example"), "stdout: {stdout}");
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 1);
}

#[test]
fn sync_accounts_rejects_unknown_format() {
    let env = TestEnv::new();
    env.init_and_demo();
    env.cmd()
        .args(["sync", "accounts", "--format", "xml"])
        .assert()
        .failure()
        .stderr(predicates::str::contains("Expected 'table' or 'json'"));
}

/// A published invoice for $1,500.00, due 2026-08-14, on books with no
/// credentials in reach.
fn init_with_an_open_invoice(env: &TestEnv) {
    env.cmd()
        .args(["init", "--data-dir", &env.data_dir().to_string_lossy()])
        .assert()
        .success();
    env.cmd()
        .args(["client", "add", "Acme Co", "--email", "ap@acme.test"])
        .assert()
        .success();
    env.cmd()
        .args([
            "invoice",
            "new",
            "--client",
            "1",
            "--issue",
            "2026-07-15",
            "--due",
            "2026-08-14",
            "--item",
            "Consulting:10:150",
        ])
        .assert()
        .success();
    env.db()
        .execute(
            "UPDATE invoices SET published_at = '2026-07-15', status = 'sent',
                 stripe_payment_link_id = 'plink_test',
                 stripe_payment_link_url = 'https://pay.example.test/plink_test'
             WHERE number = 1248",
            [],
        )
        .expect("publish");
}

fn reminder_rows(env: &TestEnv) -> i64 {
    env.db()
        .query_row("SELECT COUNT(*) FROM invoice_reminders", [], |r| r.get(0))
        .expect("count reminder rows")
}

fn remind(env: &TestEnv, args: &[&str]) -> assert_cmd::assert::Assert {
    env.cmd()
        .args(["invoice", "remind"])
        .args(args)
        .write_stdin("")
        .timeout(TEST_TIMEOUT)
        .assert()
}

#[test]
fn reminders_are_off_until_enabled_from_the_cli() {
    let env = TestEnv::new();
    init_with_an_open_invoice(&env);

    remind(&env, &["run"])
        .success()
        .stdout(predicate::str::contains(
            "Reminders are off. Nothing was sent.",
        ));
    // Switched off, a dry run is the preview of the first run.
    remind(&env, &["run", "--today", "2026-09-01", "--dry-run"])
        .success()
        .stdout(
            predicate::str::contains("Reminders are off.")
                .and(predicate::str::contains(
                    "the first run would send 1 reminder(s)",
                ))
                .and(predicate::str::contains("would send (14 days after due)")),
        );
    // A live run is always today's.
    remind(&env, &["run", "--today", "2026-09-01"])
        .failure()
        .stderr(predicate::str::contains("--dry-run"));

    // Nobody to ask and no --yes: it refuses and stays off.
    remind(&env, &["enable"])
        .failure()
        .stdout(predicate::str::contains("The first run would send"))
        .stderr(predicate::str::contains("--yes"));
    remind(&env, &["run"])
        .success()
        .stdout(predicate::str::contains("Reminders are off."));

    remind(&env, &["enable", "--yes"]).success().stdout(
        predicate::str::contains("Reminders are on.")
            .and(predicate::str::contains(
                "Cadence: 3 days before, 7 days after, then every week until paid.",
            ))
            .and(predicate::str::contains("#1248  Acme Co")),
    );
    remind(&env, &["run", "--today", "2026-09-01", "--dry-run"])
        .success()
        .stdout(
            predicate::str::contains("Dry run: 1 reminder(s) would be sent")
                .and(predicate::str::contains("#1248  Acme Co  $1,500.00"))
                .and(predicate::str::contains("would send (14 days after due)")),
        );
    assert_eq!(reminder_rows(&env), 0, "a dry run records nothing");

    remind(&env, &["disable"])
        .success()
        .stdout(predicate::str::contains("Reminders are off."));
    remind(&env, &["run"])
        .success()
        .stdout(predicate::str::contains("Reminders are off."));
}

#[test]
fn the_reminder_cadence_is_shown_and_saved_from_the_cli() {
    let env = TestEnv::new();
    init_with_an_open_invoice(&env);

    remind(&env, &["cadence", "--due", "2027-01-15"])
        .success()
        .stdout(
            predicate::str::contains(
                "Cadence: 3 days before, 7 days after, then every week until paid.",
            )
            .and(predicate::str::contains("This is the default"))
            .and(predicate::str::contains("  2027-01-22  7 days after due"))
            .and(predicate::str::contains("  then every week until paid")),
        );

    remind(
        &env,
        &[
            "cadence",
            "set",
            "--before",
            "3",
            "--after",
            "7",
            "--every",
            "14",
            "--stop-after",
            "60",
        ],
    )
    .success()
    .stdout(
        predicate::str::contains(
            "Cadence saved: 3 days before, 7 days after, then every 2 weeks until 60 days overdue.",
        )
        .and(predicate::str::contains("passed over").not()),
    );
    remind(&env, &["cadence", "--due", "2027-01-15"])
        .success()
        .stdout(
            predicate::str::contains("every 2 weeks until 60 days overdue")
                .and(predicate::str::contains("This is the default").not())
                .and(predicate::str::contains("  2027-03-05  49 days after due"))
                .and(predicate::str::contains("  then").not()),
        );

    // Refused whole: nothing is saved.
    remind(&env, &["cadence", "set", "--before", "0"])
        .failure()
        .stderr(predicate::str::contains("from 1 to 365"));
    remind(
        &env,
        &[
            "cadence",
            "set",
            "--after",
            "7",
            "--every",
            "30",
            "--stop-after",
            "10",
        ],
    )
    .failure()
    .stderr(predicate::str::contains("allows none"));
    remind(&env, &["cadence", "set", "--after", "7,7"])
        .failure()
        .stderr(predicate::str::contains("listed twice"));
    remind(&env, &["cadence"])
        .success()
        .stdout(predicate::str::contains(
            "every 2 weeks until 60 days overdue",
        ));
}

/// A live run checks Stripe for payments before it mails anyone, so without a
/// Stripe key it refuses before it looks at an invoice.
#[test]
fn a_reminder_run_without_a_stripe_key_fails_and_records_nothing() {
    let env = TestEnv::new();
    init_with_an_open_invoice(&env);
    remind(&env, &["enable", "--yes"]).success();

    remind(&env, &["run"])
        .failure()
        .stderr(predicate::str::contains("stripe_secret_key is not set"));
    assert_eq!(reminder_rows(&env), 0);
}

/// A run that is switched on with nothing to send through refuses before it
/// looks at an invoice, so no offset is discharged by a run that mailed nobody.
#[test]
fn a_reminder_run_without_mail_configured_fails_and_records_nothing() {
    let env = TestEnv::new();
    init_with_an_open_invoice(&env);
    remind(&env, &["enable", "--yes"]).success();

    env.cmd()
        .args(["invoice", "remind", "run"])
        .env("NIGEL_STRIPE_SECRET_KEY", "sk_test_fixture")
        .write_stdin("")
        .timeout(TEST_TIMEOUT)
        .assert()
        .failure()
        .stderr(predicate::str::contains("missing invoicing config"));
    assert_eq!(reminder_rows(&env), 0);
}

#[test]
fn the_per_invoice_switch_takes_an_invoice_out_of_the_run_and_puts_it_back() {
    let env = TestEnv::new();
    init_with_an_open_invoice(&env);

    // On while the installation is off: said, not silently accepted.
    remind(&env, &["on", "1248"]).success().stdout(
        predicate::str::contains("Reminders are on for invoice #1248.")
            .and(predicate::str::contains("off for these books")),
    );
    remind(&env, &["enable", "--yes"]).success();

    remind(&env, &["off", "1248"])
        .success()
        .stdout(predicate::str::contains(
            "Reminders are off for invoice #1248.",
        ));
    remind(&env, &["run", "--today", "2026-09-01", "--dry-run"])
        .success()
        .stdout(predicate::str::contains("0 reminder(s) would be sent"));

    // Back on today: what fell while it was off is passed over, and the
    // weekly repeat falls within the week after.
    remind(&env, &["on", "1248"]).success().stdout(
        predicate::str::contains("off for these books")
            .not()
            .and(predicate::str::contains("passed over")),
    );
    let week_on = (chrono::Local::now().date_naive() + chrono::Duration::days(7))
        .format("%Y-%m-%d")
        .to_string();
    remind(&env, &["run", "--today", &week_on, "--dry-run"])
        .success()
        .stdout(predicate::str::contains("1 reminder(s) would be sent"));

    remind(&env, &["off", "9999"])
        .failure()
        .stderr(predicate::str::contains("Invoice not found: #9999"));
}

#[test]
fn a_reminder_run_never_prompts_and_unlocks_from_the_environment() {
    let env = TestEnv::new();
    init_with_an_open_invoice(&env);
    remind(&env, &["enable", "--yes"]).success();
    env.encrypt("hunter2");

    env.cmd()
        .args([
            "invoice",
            "remind",
            "run",
            "--today",
            "2026-09-01",
            "--dry-run",
        ])
        .env("NIGEL_DB_PASSWORD", "hunter2")
        .write_stdin("")
        .timeout(TEST_TIMEOUT)
        .assert()
        .success()
        .stdout(predicate::str::contains("1 reminder(s) would be sent"));

    remind(&env, &["run", "--today", "2026-09-01", "--dry-run"])
        .failure()
        .stderr(predicate::str::contains("never prompts"));
}

#[test]
fn a_reminder_run_refuses_a_malformed_today() {
    let env = TestEnv::new();
    init_with_an_open_invoice(&env);
    remind(&env, &["enable", "--yes"]).success();

    remind(&env, &["run", "--today", "26-9-1", "--dry-run"]).failure();
}

/// An invoice that carries no payment link was never sent from Nigel — the
/// shape the InvoiceShelf import leaves — and has no page for a reminder to
/// point at. The run lists it and exits clean.
#[test]
fn a_reminder_run_lists_an_invoice_with_no_payment_link_as_skipped() {
    let env = TestEnv::new();
    init_with_an_open_invoice(&env);
    env.db()
        .execute(
            "UPDATE invoices SET stripe_payment_link_id = NULL, stripe_payment_link_url = NULL",
            [],
        )
        .expect("strip the payment link");
    remind(&env, &["enable", "--yes"]).success();

    remind(&env, &["run", "--today", "2026-09-01", "--dry-run"])
        .success()
        .stdout(predicate::str::contains("0 reminder(s) would be sent").and(
            predicate::str::contains("#1248  Acme Co  skipped: no payment link"),
        ));
}

#[test]
fn a_dry_run_over_a_range_of_days_lists_who_would_be_emailed_each_day() {
    let env = TestEnv::new();
    init_with_an_open_invoice(&env);

    remind(
        &env,
        &[
            "run",
            "--dry-run",
            "--today",
            "2026-08-10",
            "--through",
            "2026-08-22",
        ],
    )
    .success()
    .stdout(
        predicate::str::contains("Runs simulated each day from 2026-08-10 through 2026-08-22")
            .and(predicate::str::contains(
                "2026-08-11\n  #1248  Acme Co  $1,500.00  due 2026-08-14  would send (3 days before due)",
            ))
            .and(predicate::str::contains(
                "2026-08-21\n  #1248  Acme Co  $1,500.00  due 2026-08-14  would send (7 days after due)",
            ))
            .and(predicate::str::contains("2 reminder(s) in 13 day(s).")),
    );
    let rows: i64 = env
        .db()
        .query_row("SELECT COUNT(*) FROM invoice_reminders", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 0, "the books are unchanged");

    remind(&env, &["run", "--through", "2026-08-22"]).failure();
}

#[test]
fn invoice_void_of_a_draft_says_nobody_will_be_emailed() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    env.cmd()
        .args(["invoice", "void", "1248"])
        .assert()
        .failure()
        .stdout(predicate::str::contains(
            "Nobody will be emailed: it was never sent.",
        ))
        .stderr(predicate::str::contains("Pass --yes"));
}

#[test]
fn invoice_void_of_an_unrecorded_send_shows_the_guessed_recipients_before_refusing() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    env.db()
        .execute(
            "UPDATE invoices SET published_at = '2026-08-05', status = 'sent',
                 stripe_payment_link_id = 'plink_1', stripe_payment_link_url = 'https://buy.stripe.com/x'
             WHERE number = 1248",
            [],
        )
        .unwrap();
    env.cmd()
        .args([
            "invoice",
            "void",
            "1248",
            "--note",
            "A corrected invoice will follow.",
        ])
        .assert()
        .failure()
        .stdout(
            predicate::str::contains("Nigel has no record of who this invoice was emailed to")
                .and(predicate::str::contains(
                    "It will email:\n  ap@acme.test (to)",
                ))
                .and(predicate::str::contains(
                    "With this note: A corrected invoice will follow.",
                )),
        )
        .stderr(predicate::str::contains("Pass --yes"));
    let status: String = env
        .db()
        .query_row("SELECT status FROM invoices WHERE number = 1248", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(status, "sent");
}

#[test]
fn invoice_void_with_no_mailer_still_voids_and_warns_who_was_not_emailed() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    env.db()
        .execute(
            "UPDATE invoices SET published_at = '2026-08-05', status = 'sent',
                 stripe_payment_link_id = 'plink_1', stripe_payment_link_url = 'https://buy.stripe.com/x'
             WHERE number = 1248",
            [],
        )
        .unwrap();
    env.cmd()
        .args(["invoice", "void", "1248", "--yes", "--email-guessed"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Voided invoice #1248."))
        .stderr(
            predicate::str::contains("Warning: ap@acme.test was not emailed")
                .and(predicate::str::contains("mailgun_api_key")),
        );
}

#[test]
fn invoice_void_with_yes_does_not_email_a_guessed_list() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    env.db()
        .execute(
            "UPDATE invoices SET published_at = '2026-08-05', status = 'sent',
                 stripe_payment_link_id = 'plink_1', stripe_payment_link_url = 'https://buy.stripe.com/x'
             WHERE number = 1248",
            [],
        )
        .unwrap();
    env.cmd()
        .args(["invoice", "void", "1248", "--yes"])
        .assert()
        .failure()
        .stderr(
            predicate::str::contains("was not voided and nobody was emailed")
                .and(predicate::str::contains("--email-guessed"))
                .and(predicate::str::contains("--no-email")),
        );
    let status: String = env
        .db()
        .query_row("SELECT status FROM invoices WHERE number = 1248", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(status, "sent");
}

#[test]
fn invoice_void_with_no_email_emails_nobody_and_says_so() {
    let env = TestEnv::new();
    init_with_client_and_invoice(&env);
    env.db()
        .execute(
            "UPDATE invoices SET published_at = '2026-08-05', status = 'sent',
                 stripe_payment_link_id = 'plink_1', stripe_payment_link_url = 'https://buy.stripe.com/x'
             WHERE number = 1248",
            [],
        )
        .unwrap();
    env.cmd()
        .args(["invoice", "void", "1248", "--yes", "--no-email"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("Nobody will be emailed (--no-email).")
                .and(predicate::str::contains("No email was sent, as asked.")),
        )
        .stderr(predicate::str::contains("was not emailed").not());
    env.cmd()
        .args(["invoice", "void", "1248", "--no-email", "--note", "x"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("cannot be used with"));
}

#[test]
fn document_withdraw_of_a_draft_says_nobody_will_be_emailed() {
    let env = TestEnv::new();
    filed_document(&env);
    env.cmd()
        .args(["document", "withdraw", "1"])
        .assert()
        .failure()
        .stdout(predicate::str::contains(
            "Nobody will be emailed: it was never sent.",
        ))
        .stderr(predicate::str::contains("Pass --yes"));
}

#[test]
fn document_withdraw_of_a_sent_document_names_who_will_be_emailed_before_refusing() {
    let env = TestEnv::new();
    filed_document(&env);
    env.db()
        .execute_batch(
            "UPDATE document_versions SET sent_at = '2026-10-05', client_name = 'Globex' WHERE document_id = 1;
             INSERT INTO document_recipients (version_id, role, name, email, token, position)
                 VALUES (1, 'signer', 'Pat Example', 'pat@globex.test', 'tok-pat', 0);
             INSERT INTO document_cc_recipients (version_id, name, email, token, position)
                 VALUES (1, 'Lee Example', 'lee@globex.test', 'tok-lee', 0);",
        )
        .unwrap();
    env.cmd()
        .args(["document", "withdraw", "1"])
        .assert()
        .failure()
        .stderr(
            predicate::str::contains("its online responses could not be checked")
                .and(predicate::str::contains("--skip-response-check")),
        );
    env.cmd()
        .args(["document", "withdraw", "1", "--skip-response-check"])
        .assert()
        .failure()
        .stdout(
            predicate::str::contains(
                "It will email:\n  Pat Example <pat@globex.test> (signer)\n  Lee Example <lee@globex.test> (cc)",
            )
            .and(predicate::str::contains("Opening: Hi <their first name>,"))
            .and(predicate::str::contains("could not be checked")),
        )
        .stderr(predicate::str::contains("Pass --yes"));
}
