//! The endpoint URL a bridge is given, and which of a server's endpoints
//! to connect to.

use ua::crypto::SecurityPolicy;
use ua::types::{EndpointDescription, MessageSecurityMode, UserTokenType};

/// `addr` as a full endpoint URL: `opc.tcp://` and port 4840 are added
/// when left out.
pub(super) fn url(addr: &str) -> Result<String, String> {
    let addr = addr.trim();
    if addr.is_empty() {
        return Err("give the server's endpoint, such as opc.tcp://10.0.0.5:4840".into());
    }
    let rest = match addr.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("opc.tcp") => rest,
        Some((scheme, _)) => {
            return Err(format!("{scheme}:// is not supported, only opc.tcp://"));
        }
        None => addr,
    };
    let (authority, path) = split(rest);
    if authority.is_empty() {
        return Err(format!("{addr:?} names no host"));
    }
    let has_port = !authority.ends_with(']')
        && authority
            .rsplit_once(':')
            .is_some_and(|(_, port)| port.parse::<u16>().is_ok());
    Ok(if has_port {
        format!("opc.tcp://{authority}{path}")
    } else {
        format!("opc.tcp://{authority}:4840{path}")
    })
}

/// A URL after its scheme, as host and port, and the path.
fn split(rest: &str) -> (&str, &str) {
    match rest.find('/') {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    }
}

fn after_scheme(url: &str) -> &str {
    url.split_once("://").map_or(url, |(_, rest)| rest)
}

fn path_of(url: &str) -> &str {
    split(after_scheme(url)).1.trim_end_matches('/')
}

fn supports(endpoint: &EndpointDescription, token: UserTokenType) -> bool {
    match &endpoint.user_identity_tokens {
        None => token == UserTokenType::Anonymous,
        Some(policies) => policies.iter().any(|p| p.token_type == token),
    }
}

/// The endpoint of `endpoints` with `policy`, `mode` and a `token` sign
/// in, preferring one on the path `url` names, then the most secure. Its
/// URL takes `url`'s host and port: a server often names itself by a host
/// name the gateway cannot resolve. Refuses, listing what the server does
/// offer, when none fits.
pub(super) fn pick(
    endpoints: &[EndpointDescription],
    url: &str,
    policy: SecurityPolicy,
    mode: MessageSecurityMode,
    token: UserTokenType,
) -> Result<EndpointDescription, String> {
    let chosen = endpoints
        .iter()
        .filter(|e| {
            e.security_mode == mode
                && SecurityPolicy::from_uri(e.security_policy_uri.as_ref()) == policy
                && supports(e, token)
        })
        .max_by_key(|e| {
            (
                path_of(e.endpoint_url.as_ref()) == path_of(url),
                e.security_level,
            )
        });
    let Some(chosen) = chosen else {
        let offered: Vec<String> = endpoints
            .iter()
            .map(|e| {
                format!(
                    "{} {}",
                    super::policy_name(SecurityPolicy::from_uri(e.security_policy_uri.as_ref())),
                    e.security_mode
                )
            })
            .collect();
        let who = if token == UserTokenType::UserName {
            "a user name"
        } else {
            "anonymous sign in"
        };
        return Err(format!(
            "the server has no endpoint for {} {mode} with {who}; it offers {}",
            super::policy_name(policy),
            if offered.is_empty() {
                "none".to_string()
            } else {
                offered.join(", ")
            }
        ));
    };
    let mut endpoint = chosen.clone();
    let (ours, _) = split(after_scheme(url));
    let (_, path) = split(after_scheme(endpoint.endpoint_url.as_ref()));
    endpoint.endpoint_url = format!("opc.tcp://{ours}{path}").into();
    Ok(endpoint)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ua::types::UserTokenPolicy;

    #[test]
    fn an_address_becomes_an_endpoint_url() {
        assert_eq!(url("10.0.0.5"), Ok("opc.tcp://10.0.0.5:4840".into()));
        assert_eq!(url("plc:4841/ua"), Ok("opc.tcp://plc:4841/ua".into()));
        assert_eq!(
            url("OPC.TCP://[::1]/x"),
            Ok("opc.tcp://[::1]:4840/x".into())
        );
        assert_eq!(url("[::1]:4855"), Ok("opc.tcp://[::1]:4855".into()));
        assert!(url("http://plc").is_err());
        assert!(url(" ").is_err());
    }

    fn endpoint(
        url: &str,
        policy: SecurityPolicy,
        mode: MessageSecurityMode,
    ) -> EndpointDescription {
        let mut e: EndpointDescription =
            (url, policy.to_uri(), mode, UserTokenPolicy::anonymous()).into();
        e.security_level = if mode == MessageSecurityMode::None {
            0
        } else {
            3
        };
        e
    }

    #[test]
    fn the_endpoint_that_fits_is_picked_on_our_host() {
        let offered = [
            endpoint(
                "opc.tcp://PLC-01:4840/",
                SecurityPolicy::None,
                MessageSecurityMode::None,
            ),
            endpoint(
                "opc.tcp://PLC-01:4840/",
                SecurityPolicy::Basic256Sha256,
                MessageSecurityMode::SignAndEncrypt,
            ),
        ];
        let picked = pick(
            &offered,
            "opc.tcp://10.0.0.5:4840",
            SecurityPolicy::Basic256Sha256,
            MessageSecurityMode::SignAndEncrypt,
            UserTokenType::Anonymous,
        )
        .unwrap();
        assert_eq!(picked.endpoint_url.as_ref(), "opc.tcp://10.0.0.5:4840/");
        let none = pick(
            &offered,
            "opc.tcp://10.0.0.5:4840",
            SecurityPolicy::Aes256Sha256RsaPss,
            MessageSecurityMode::Sign,
            UserTokenType::Anonymous,
        )
        .unwrap_err();
        assert!(
            none.contains("it offers None None, Basic256Sha256 SignAndEncrypt"),
            "{none}"
        );
        let user = pick(
            &offered,
            "opc.tcp://10.0.0.5:4840",
            SecurityPolicy::None,
            MessageSecurityMode::None,
            UserTokenType::UserName,
        );
        assert!(user.unwrap_err().contains("a user name"));
    }
}
