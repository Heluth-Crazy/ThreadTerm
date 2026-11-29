//! Session locators exchanged between paired ThreadTerm computers.
//!
//! These links stay inside ThreadTerm's command palette.  They are deliberately
//! not registered with Windows, so pasting one is the only way to open it.

use anyhow::{Context as _, Result, ensure};
use threadterm_client::peer::normalize_pin;
use url::Url;

const SCHEME: &str = "threadterm";
const HOST: &str = "session";
const VERSION: &str = "1";
const MAX_TITLE_CHARS: usize = 80;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SessionLink {
    pub host: String,
    pub id: String,
    /// Display-only text. A session id remains authoritative.
    pub title: String,
}

fn display_title(title: &str) -> String {
    title.chars().take(MAX_TITLE_CHARS).collect()
}

fn session_id(id: &str) -> Result<&str> {
    ensure!(
        !id.trim().is_empty(),
        "Session link is missing a session id"
    );
    ensure!(
        !id.chars().any(char::is_control),
        "Session link has an invalid session id"
    );
    Ok(id)
}

/// Builds the portable session locator. `host` is always a normalized TLS
/// fingerprint, whether it denotes this runtime or a registered computer.
pub(crate) fn build_session_link(host: &str, id: &str, title: &str) -> Result<String> {
    let host = normalize_pin(host)?;
    let id = session_id(id)?;
    let mut url = Url::parse(&format!("{SCHEME}://{HOST}"))?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("v", VERSION);
        query.append_pair("host", &host);
        query.append_pair("id", id);
        let title = display_title(title);
        query.append_pair("t", &title);
    }
    Ok(url.into())
}

/// Parses exactly the versioned locator this app emits. Extra query parameters
/// are reserved for future versions and therefore ignored.
pub(crate) fn parse_session_link(value: &str) -> Result<SessionLink> {
    let url = Url::parse(value.trim()).context("Invalid session link")?;
    ensure!(
        url.scheme() == SCHEME
            && url.host_str() == Some(HOST)
            && url.path().is_empty()
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none(),
        "Invalid session link"
    );
    let mut version = None;
    let mut host = None;
    let mut id = None;
    let mut title = None;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "v" => version = Some(value.into_owned()),
            "host" => host = Some(value.into_owned()),
            "id" => id = Some(value.into_owned()),
            "t" => title = Some(value.into_owned()),
            _ => {}
        }
    }
    ensure!(
        version.as_deref() == Some(VERSION),
        "Unsupported session link version"
    );
    let host = normalize_pin(&host.context("Session link is missing a host")?)?;
    let id = session_id(&id.context("Session link is missing a session id")?)?.to_owned();
    Ok(SessionLink {
        host,
        id,
        title: display_title(title.as_deref().unwrap_or_default()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FINGERPRINT: &str = "aa:bb:cc:dd:ee:ff:00:11:22:33:44:55:66:77:88:99:aa:bb:cc:dd:ee:ff:00:11:22:33:44:55:66:77:88:99";

    #[test]
    fn round_trip_normalizes_and_encodes_display_title() {
        let link = build_session_link(FINGERPRINT, "session-42", "Cards & review").unwrap();
        assert!(link.contains("t=Cards+%26+review"));
        assert_eq!(
            parse_session_link(&link).unwrap(),
            SessionLink {
                host: "AABBCCDDEEFF00112233445566778899AABBCCDDEEFF00112233445566778899".into(),
                id: "session-42".into(),
                title: "Cards & review".into(),
            }
        );
    }

    #[test]
    fn ignores_future_parameters_and_limits_display_title() {
        let link = format!(
            "threadterm://session?v=1&host={}&id=x&t={}&next=ignored",
            "ab".repeat(32),
            "中".repeat(81)
        );
        let parsed = parse_session_link(&link).unwrap();
        assert_eq!(parsed.title.chars().count(), 80);
    }

    #[test]
    fn rejects_wrong_version_or_missing_required_fields() {
        let host = "ab".repeat(32);
        for link in [
            format!("threadterm://session?v=2&host={host}&id=x"),
            "threadterm://session?v=1&id=x".into(),
            format!("threadterm://session?v=1&host={host}"),
        ] {
            assert!(parse_session_link(&link).is_err(), "{link}");
        }
    }

    #[test]
    fn parser_and_machine_registry_share_fingerprint_normalization() {
        let lower_with_colons = FINGERPRINT;
        let link = format!("threadterm://session?v=1&host={lower_with_colons}&id=x");
        assert_eq!(
            parse_session_link(&link).unwrap().host,
            normalize_pin(lower_with_colons).unwrap()
        );
    }
}
