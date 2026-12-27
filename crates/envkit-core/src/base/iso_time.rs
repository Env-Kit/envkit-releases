//! ISO 8601 times from outside EnvKit (files a user can edit, answers of a server), read strictly.

/// An ISO 8601 time (`2026-12-31`, `2026-12-31T21:59:59Z`, `…T21:59:59.000+02:00`) as unix ms;
/// a time without an offset is read as UTC.
pub fn parse_iso_ms(s: &str) -> Option<i64> {
    let s = s.trim();
    let b = s.as_bytes();
    let n = |r: std::ops::Range<usize>| -> Option<i64> {
        let t = s.get(r)?;
        (!t.is_empty() && t.bytes().all(|c| c.is_ascii_digit())).then(|| t.parse().ok()).flatten()
    };
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let (y, mo, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let date = time::Date::from_calendar_date(i32::try_from(y).ok()?, time::Month::try_from(u8::try_from(mo).ok()?).ok()?, u8::try_from(d).ok()?).ok()?;
    let (mut hh, mut mm, mut ss, mut ms, mut offset_s) = (0i64, 0i64, 0i64, 0i64, 0i64);
    if b.len() > 10 {
        if !matches!(b[10], b'T' | b't' | b' ') || b.len() < 16 || b[13] != b':' {
            return None;
        }
        hh = n(11..13)?;
        mm = n(14..16)?;
        let mut i = 16;
        if b.get(i) == Some(&b':') {
            ss = n(17..19)?;
            i = 19;
            if b.get(i) == Some(&b'.') {
                let start = i + 1;
                let mut end = start;
                while b.get(end).is_some_and(u8::is_ascii_digit) {
                    end += 1;
                }
                if end == start {
                    return None;
                }
                let frac = &s[start..end.min(start + 3)];
                ms = frac.parse::<i64>().ok()? * 10i64.pow(3 - frac.len() as u32);
                i = end;
            }
        }
        match b.get(i) {
            None => {}
            Some(b'Z' | b'z') if i + 1 == b.len() => {}
            Some(sign @ (b'+' | b'-')) if b.len() == i + 6 && b[i + 3] == b':' => {
                let off = n(i + 1..i + 3)? * 3600 + n(i + 4..i + 6)? * 60;
                offset_s = if *sign == b'+' { off } else { -off };
            }
            _ => return None,
        }
        if hh > 23 || mm > 59 || ss > 59 {
            return None;
        }
    }
    let days = i64::from(date.to_julian_day()) - i64::from(time::Date::from_calendar_date(1970, time::Month::January, 1).ok()?.to_julian_day());
    Some((days * 86_400 + hh * 3600 + mm * 60 + ss - offset_s) * 1000 + ms)
}

/// Unix ms as `toISOString()` writes it: `2026-12-31T21:59:59.000Z`.
pub fn iso_from_ms(ms: i64) -> Option<String> {
    let t = time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).ok()?;
    Some(format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z", t.year(), u8::from(t.month()), t.day(), t.hour(), t.minute(), t.second(), t.millisecond()))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn iso_times() {
        assert_eq!(parse_iso_ms("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(parse_iso_ms("1970-01-02"), Some(86_400_000));
        assert_eq!(parse_iso_ms("2026-11-23T12:00:00.5Z"), Some(parse_iso_ms("2026-11-23T12:00:00Z").unwrap() + 500));
        for bad in ["", "2026", "2026-13-01", "2026-11-23T25:00:00Z", "2026-11-23T12:00:00X", "2026-11-23T12:00:00.Z", "soon"] {
            assert_eq!(parse_iso_ms(bad), None, "{bad}");
        }
        assert_eq!(iso_from_ms(parse_iso_ms("2026-12-31T21:59:59.000Z").unwrap()).as_deref(), Some("2026-12-31T21:59:59.000Z"));
    }
}
