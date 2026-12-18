/// Format a float as a dollar amount with thousands separators: $1,234.56
pub fn money(val: f64) -> String {
    let negative = val < 0.0;
    let abs = val.abs();
    let cents = format!("{:.2}", abs);
    let parts: Vec<&str> = cents.split('.').collect();
    let int_part = parts[0];
    let dec_part = parts[1];

    let mut with_commas = String::new();
    for (i, c) in int_part.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            with_commas.push(',');
        }
        with_commas.push(c);
    }
    let with_commas: String = with_commas.chars().rev().collect();

    if negative {
        format!("-${with_commas}.{dec_part}")
    } else {
        format!("${with_commas}.{dec_part}")
    }
}

/// Format an integer with thousands separators: 1,224
/// A `YYYY-MM-DD` date as a person writes it, `December 11, 2026`; any other
/// text comes back as it is.
pub fn long_date(date: &str) -> String {
    chrono::NaiveDate::parse_from_str(date.trim(), "%Y-%m-%d")
        .map(|d| d.format("%B %-d, %Y").to_string())
        .unwrap_or_else(|_| date.to_string())
}

pub fn number(val: i64) -> String {
    let negative = val < 0;
    let abs = val.unsigned_abs().to_string();
    let mut with_commas = String::new();
    for (i, c) in abs.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            with_commas.push(',');
        }
        with_commas.push(c);
    }
    let with_commas: String = with_commas.chars().rev().collect();
    if negative {
        format!("-{with_commas}")
    } else {
        with_commas
    }
}

/// Format a byte count as a human-readable string: "1.2 KB", "3.4 MB"
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;

    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Reduce a display string to a filename-safe slug: "BofA Checking" -> "bofa-checking"
pub fn slugify(value: &str) -> String {
    let mut slug = String::new();
    for c in value.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.trim_matches('-').to_string()
}

/// Replaces every control character but newline — a carriage return
/// included — and every bidirectional formatting character with a space, so
/// text a recipient typed cannot move the cursor, overwrite a line, rewrite
/// the terminal or reorder what is printed around it.
pub fn printable(text: &str) -> String {
    text.chars()
        .map(|c| {
            if (c != '\n' && c.is_control()) || is_bidi_control(c) {
                ' '
            } else {
                c
            }
        })
        .collect()
}

/// The Unicode bidirectional formatting characters: the marks, the embeddings
/// and overrides, and the isolates.
fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_date_writes_the_month_out_and_passes_anything_else_through() {
        assert_eq!(long_date("2026-12-11"), "December 11, 2026");
        assert_eq!(long_date("2026-03-05"), "March 5, 2026");
        assert_eq!(long_date(""), "");
        assert_eq!(long_date("someday"), "someday");
    }

    #[test]
    fn test_slugify() {
        assert_eq!(slugify("BofA Checking"), "bofa-checking");
        assert_eq!(slugify("Taxes & Licenses"), "taxes-licenses");
        assert_eq!(slugify("  Meals  "), "meals");
        assert_eq!(slugify("Office/Supplies"), "office-supplies");
        assert_eq!(slugify("---"), "");
        assert_eq!(slugify("Café"), "caf");
    }

    #[test]
    fn test_money_formatting() {
        assert_eq!(money(1234.56), "$1,234.56");
        assert_eq!(money(-500.00), "-$500.00");
        assert_eq!(money(0.0), "$0.00");
        assert_eq!(money(1000000.99), "$1,000,000.99");
        assert_eq!(money(42.10), "$42.10");
    }

    #[test]
    fn test_format_bytes() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1.0 KB");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(1_048_576), "1.0 MB");
        assert_eq!(format_bytes(1_073_741_824), "1.0 GB");
    }
}
