//! Secrets taken out of text the console passes on from its host, such as
//! log lines, before a page or a support bundle shows them: tokens by their
//! known prefixes, the setup link's token, `token=` and `password=` values,
//! and the user and password in a URL.

/// Prefixes of tokens and keys CLASP makes. What follows one is hidden.
const PREFIXES: &[&str] = &["cpsk_", "ckey_", "cbrg_", "clasp_ck_"];
/// Words whose value is hidden: what follows up to a space or `&`.
const KEYS: &[&str] = &["setup#", "token=", "password=", "secret="];

const HIDDEN: &str = "(hidden)";

pub(crate) fn redact(text: &str) -> String {
    // Values first: a key's value may itself start with a prefix.
    let mut out = text.to_string();
    for key in KEYS {
        out = hide_after(&out, key, |c| !c.is_whitespace() && !"&\"',;)".contains(c));
    }
    for prefix in PREFIXES {
        out = hide_after(&out, prefix, |c| {
            c.is_ascii_alphanumeric() || "_-".contains(c)
        });
    }
    hide_url_credentials(&out)
}

/// Replace the run of characters `keep` accepts after each `marker`.
fn hide_after(text: &str, marker: &str, keep: impl Fn(char) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(marker) {
        let (before, after) = rest.split_at(at + marker.len());
        out.push_str(before);
        let end = after.find(|c: char| !keep(c)).unwrap_or(after.len());
        if end > 0 {
            out.push_str(HIDDEN);
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

/// `scheme://user:password@host` becomes `scheme://(hidden)@host`, and so
/// does `scheme://token@host` (a NATS token, a Redis password): whatever
/// comes before an `@` in the authority is taken as credentials.
fn hide_url_credentials(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (before, after) = rest.split_at(at + 3);
        out.push_str(before);
        let authority = after
            .find(|c: char| c == '/' || c.is_whitespace())
            .unwrap_or(after.len());
        match after[..authority].rfind('@') {
            Some(user_end) if user_end > 0 => {
                out.push_str(HIDDEN);
                rest = &after[user_end..];
            }
            _ => rest = after,
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::redact;

    #[test]
    fn tokens_and_links_are_hidden() {
        assert_eq!(
            redact(
                "Open this link: http://127.0.0.1:7380/setup#abcDEF123 (the token is also in x)"
            ),
            "Open this link: http://127.0.0.1:7380/setup#(hidden) (the token is also in x)"
        );
        assert_eq!(
            redact("rejected cpsk_abc-def from 10.0.0.2"),
            "rejected cpsk_(hidden) from 10.0.0.2"
        );
        assert_eq!(
            redact("dial ws://hub:7330/?token=ckey_abc&x=1"),
            "dial ws://hub:7330/?token=(hidden)&x=1"
        );
        assert_eq!(
            redact("bus nats://relay:s3cret@nats.lan:4222 is down"),
            "bus nats://(hidden)@nats.lan:4222 is down"
        );
        assert_eq!(
            redact("bus nats://s3cretToken@nats.lan:4222 and redis://:pw@cache/0"),
            "bus nats://(hidden)@nats.lan:4222 and redis://(hidden)@cache/0"
        );
    }

    #[test]
    fn plain_text_is_left_alone() {
        let text = "Session 4f2 is not keeping up: 120 messages dropped at http://host/path";
        assert_eq!(redact(text), text);
        assert_eq!(redact("user@example.com wrote"), "user@example.com wrote");
    }
}
