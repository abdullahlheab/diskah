/// Formats bytes with three significant digits, so that they match what the
/// system shows: 1 KB is 1024 bytes in Windows Explorer, but 1000 in Finder and
/// most file managers on Linux.
pub fn format_size(bytes: u64) -> String {
    format_in_steps(bytes, if cfg!(windows) { 1024 } else { 1000 })
}

fn format_in_steps(bytes: u64, step: u32) -> String {
    const UNITS: [&str; 6] = ["KB", "MB", "GB", "TB", "PB", "EB"];
    if bytes < step.into() {
        return format!("{bytes} B");
    }
    let step = f64::from(step);
    let mut value = bytes as f64 / step;
    let mut unit = 0;
    // 999.5 would print as "1000", so move on to the next unit first.
    while value >= 999.5 && unit < UNITS.len() - 1 {
        value /= step;
        unit += 1;
    }
    let decimals = match value {
        v if v < 9.995 => 2,
        v if v < 99.95 => 1,
        _ => 0,
    };
    format!("{value:.decimals$} {}", UNITS[unit])
}

/// Formats a count with thousands separators.
pub fn format_count(count: u64) -> String {
    let digits = count.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// Formats seconds since 1970 as a `2026-12-31` date, in UTC.
pub fn format_date(seconds: u32) -> String {
    // Days to calendar date, after Howard Hinnant's `civil_from_days`. Years
    // run from March here, which puts the leap day last.
    let days = seconds / 86_400 + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 { shifted_month + 3 } else { shifted_month - 9 };
    let year = year_of_era + era * 400 + u32::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_in_steps_of_1024() {
        for (bytes, expected) in [
            (0, "0 B"),
            (1023, "1023 B"),
            (1024, "1.00 KB"),
            (1536, "1.50 KB"),
            (10 * 1024, "10.0 KB"),
            (500 * 1024 * 1024, "500 MB"),
            (1023 * 1024, "1.00 MB"),
            (u64::MAX, "16.0 EB"),
        ] {
            assert_eq!(format_in_steps(bytes, 1024), expected);
        }
    }

    #[test]
    fn sizes_in_steps_of_1000() {
        for (bytes, expected) in [
            (999, "999 B"),
            (1000, "1.00 KB"),
            (343_073_095_680, "343 GB"),
            (999_500, "1.00 MB"),
            (u64::MAX, "18.4 EB"),
        ] {
            assert_eq!(format_in_steps(bytes, 1000), expected);
        }
    }

    #[test]
    fn dates() {
        for (seconds, expected) in [
            (0, "1970-01-01"),
            (951_782_400, "2000-02-29"),
            (951_868_800, "2000-03-01"),
            (1_735_689_599, "2024-12-31"),
            (1_735_689_600, "2025-01-01"),
        ] {
            assert_eq!(format_date(seconds), expected);
        }
    }

    #[test]
    fn counts() {
        for (count, expected) in [(0, "0"), (999, "999"), (1000, "1,000"), (1234567, "1,234,567")] {
            assert_eq!(format_count(count), expected);
        }
    }
}
