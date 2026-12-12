//! Reading and redacting a NATS server URL, which may list several seed
//! servers separated by commas.

/// Seeds of a URL list such as `nats://a:4222,nats://b:4222`.
fn seeds(url: &str) -> impl Iterator<Item = &str> {
    url.split(',').map(str::trim)
}

/// NATS credentials written into a server URL: `user:password@host` gives
/// a user and a password, `token@host` a token alone. Percent escapes are
/// decoded. With several seeds, the first one carrying userinfo gives
/// them. `None` when no seed carries userinfo.
///
/// The NATS client ignores userinfo in the URL, so the relay reads it here
/// and passes it on as an explicit auth method.
pub fn nats_url_credentials(url: &str) -> Option<(String, Option<String>)> {
    seeds(url).find_map(seed_credentials)
}

fn seed_credentials(url: &str) -> Option<(String, Option<String>)> {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = &rest[..rest.find('/').unwrap_or(rest.len())];
    let (userinfo, _) = authority.rsplit_once('@')?;
    let (user, password) = match userinfo.split_once(':') {
        Some((user, password)) => (user, Some(percent_decode(password))),
        None => (userinfo, None),
    };
    Some((percent_decode(user), password))
}

/// Remove the userinfo part (`user:password@`) of every seed of a URL so it
/// can be logged.
pub fn redact_url(url: &str) -> String {
    seeds(url).map(redact_seed).collect::<Vec<_>>().join(",")
}

fn redact_seed(url: &str) -> String {
    let (scheme, rest) = match url.split_once("://") {
        Some((scheme, rest)) => (Some(scheme), rest),
        None => (None, url),
    };
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let rest = match rest[..authority_end].rfind('@') {
        Some(at) => format!("***@{}", &rest[at + 1..]),
        None => rest.to_string(),
    };
    match scheme {
        Some(scheme) => format!("{}://{}", scheme, rest),
        None => rest,
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && bytes[i + 1].is_ascii_hexdigit()
            && bytes[i + 2].is_ascii_hexdigit()
        {
            let hex = |b: u8| (b as char).to_digit(16).unwrap_or(0) as u8;
            out.push(hex(bytes[i + 1]) << 4 | hex(bytes[i + 2]));
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_url_hides_credentials() {
        assert_eq!(redact_url("nats://nats:4222"), "nats://nats:4222");
        assert_eq!(
            redact_url("nats://user:pw@nats:4222"),
            "nats://***@nats:4222"
        );
        assert_eq!(
            redact_url("tls://tok@nats:4222/x@y"),
            "tls://***@nats:4222/x@y"
        );
        assert_eq!(redact_url("user:pw@nats:4222"), "***@nats:4222");
        assert_eq!(redact_url("nats:4222"), "nats:4222");
    }

    #[test]
    fn every_seed_is_redacted() {
        assert_eq!(
            redact_url("nats://a:pw@n1:4222, nats://b:pw2@n2:4222"),
            "nats://***@n1:4222,nats://***@n2:4222"
        );
    }

    #[test]
    fn credentials_come_from_the_first_seed_that_has_them() {
        assert_eq!(
            nats_url_credentials("nats://n1:4222,nats://relay:pw@n2:4222"),
            Some(("relay".to_string(), Some("pw".to_string())))
        );
        assert_eq!(nats_url_credentials("nats://n1:4222,nats://n2:4222"), None);
    }
}
