//! When the relay's certificate ends: the first certificate in the
//! `--cert` file, read far enough to find its validity (X.509's
//! `tbsCertificate.validity.notAfter`).

use std::path::Path;

/// When the first certificate in the PEM file at `path` stops being
/// valid, in seconds since the Unix epoch.
pub(super) fn not_after(path: &Path) -> Result<i64, String> {
    let pem = std::fs::read(path).map_err(|e| format!("could not read it: {e}"))?;
    let der = rustls_pemfile::certs(&mut pem.as_slice())
        .next()
        .ok_or("it holds no certificate")?
        .map_err(|e| format!("it is not a PEM certificate: {e}"))?;
    not_after_der(der.as_ref())
}

/// The same from one certificate in DER.
pub(super) fn not_after_der(der: &[u8]) -> Result<i64, String> {
    let bad = |what: &str| format!("the certificate is malformed: {what}");
    let (cert, _) = expect(der, 0x30).ok_or_else(|| bad("no certificate"))?;
    let (tbs, _) = expect(cert, 0x30).ok_or_else(|| bad("no body"))?;
    let (tag, _, mut rest) = tlv(tbs).ok_or_else(|| bad("empty body"))?;
    // An explicit version comes first in v2 and v3 certificates.
    if tag == 0xA0 {
        let (_, _, after) = tlv(rest).ok_or_else(|| bad("no serial number"))?;
        rest = after;
    }
    for what in ["signature algorithm", "issuer"] {
        let (_, after) = expect(rest, 0x30).ok_or_else(|| bad(what))?;
        rest = after;
    }
    let (validity, _) = expect(rest, 0x30).ok_or_else(|| bad("no validity"))?;
    let (_, _, after) = tlv(validity).ok_or_else(|| bad("no start date"))?;
    let (tag, time, _) = tlv(after).ok_or_else(|| bad("no end date"))?;
    let text = std::str::from_utf8(time).map_err(|_| bad("an unreadable end date"))?;
    match tag {
        0x17 => time_of(text, false),
        0x18 => time_of(text, true),
        _ => None,
    }
    .ok_or_else(|| bad("an unreadable end date"))
}

/// One DER element: its tag, its content and what follows it.
fn tlv(data: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = data.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (len, rest) = if first < 0x80 {
        (first as usize, rest)
    } else {
        let n = (first & 0x7f) as usize;
        if n == 0 || n > 4 || rest.len() < n {
            return None;
        }
        let len = rest[..n].iter().fold(0usize, |a, b| (a << 8) | *b as usize);
        (len, &rest[n..])
    };
    if rest.len() < len {
        return None;
    }
    Some((tag, &rest[..len], &rest[len..]))
}

/// The element at the start of `data` if it has `tag`: its content and
/// what follows.
fn expect(data: &[u8], tag: u8) -> Option<(&[u8], &[u8])> {
    let (found, content, rest) = tlv(data)?;
    (found == tag).then_some((content, rest))
}

/// `YYMMDDHHMMSSZ` (UTCTime) or `YYYYMMDDHHMMSSZ` (GeneralizedTime).
fn time_of(text: &str, four_digit_year: bool) -> Option<i64> {
    let digits = text.strip_suffix('Z')?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (year, rest) = if four_digit_year {
        (digits.get(..4)?.parse::<i64>().ok()?, digits.get(4..)?)
    } else {
        let yy = digits.get(..2)?.parse::<i64>().ok()?;
        (
            if yy >= 50 { 1900 + yy } else { 2000 + yy },
            digits.get(2..)?,
        )
    };
    if rest.len() != 10 {
        return None;
    }
    let part = |at: usize| rest[at..at + 2].parse::<i64>().ok();
    let (month, day, hour, minute, second) = (part(0)?, part(2)?, part(4)?, part(6)?, part(8)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second)
}

/// Days since the Unix epoch of a civil date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `2026-12-27` for a time in seconds since the Unix epoch, in UTC.
pub(super) fn date(secs: i64) -> String {
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pem_ending(year: i32, month: u8, day: u8) -> String {
        let mut params = rcgen::CertificateParams::new(vec!["localhost".into()]).unwrap();
        params.not_after = rcgen::date_time_ymd(year, month, day);
        let key = rcgen::KeyPair::generate().unwrap();
        params.self_signed(&key).unwrap().pem()
    }

    #[test]
    fn the_end_date_is_read_from_a_pem_file() {
        let dir = std::env::temp_dir().join(format!("clasp-relay-cert-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (year, expected) in [(2031, "2031-03-09"), (2051, "2051-03-09")] {
            let path = dir.join(format!("cert-{year}.pem"));
            std::fs::write(&path, pem_ending(year, 3, 9)).unwrap();
            let end = not_after(&path).unwrap();
            assert_eq!(date(end), expected);
        }
        let empty = dir.join("empty.pem");
        std::fs::write(&empty, "").unwrap();
        assert!(not_after(&empty).unwrap_err().contains("no certificate"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn broken_der_is_refused_not_panicked_on() {
        for bytes in [
            &[][..],
            &[0x30],
            &[0x30, 0x84, 0xff, 0xff, 0xff, 0xff],
            &[0x30, 0x02, 0x30, 0x00],
        ] {
            assert!(not_after_der(bytes).is_err(), "{bytes:?}");
        }
    }

    #[test]
    fn dates_round_trip() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(date(days_from_civil(2000, 2, 29) * 86_400), "2000-02-29");
        assert_eq!(
            time_of("491231235959Z", false),
            Some(days_from_civil(2049, 12, 31) * 86_400 + 86_399)
        );
        assert_eq!(
            time_of("500101000000Z", false),
            Some(days_from_civil(1950, 1, 1) * 86_400)
        );
        assert!(time_of("20501301000000Z", true).is_none());
    }
}
