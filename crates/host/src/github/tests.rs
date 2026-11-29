use reqwest::header::HeaderValue;

use super::*;

fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
    pairs
        .iter()
        .map(|(name, value)| {
            (
                reqwest::header::HeaderName::from_static(name),
                HeaderValue::from_str(value).unwrap(),
            )
        })
        .collect()
}

fn web() -> Url {
    Url::parse("https://github.com/").unwrap()
}

fn kind(status: u16, pairs: &[(&'static str, &str)], body: &str) -> Option<ErrorKind> {
    classify(status, &headers(pairs), body.as_bytes(), 1_000, &web())
        .map(|error| api_failure(error).kind)
}

#[test]
fn a_secondary_rate_limit_asks_to_slow_down() {
    let said = |pairs: &[(&'static str, &str)]| {
        classify(403, &headers(pairs), b"{}", 1_000, &web())
            .map(|error| api_failure(error).message)
            .unwrap()
    };
    let secondary = said(&[("retry-after", "60"), ("x-ratelimit-remaining", "4000")]);
    assert!(
        secondary.starts_with("GitHub asked L1 Git to slow down"),
        "{secondary}"
    );
    assert!(secondary.ends_with("Try again in a minute."), "{secondary}");
    let primary = said(&[("x-ratelimit-remaining", "0")]);
    assert!(primary.contains("used up"), "{primary}");
}

#[test]
fn classify_statuses() {
    assert_eq!(kind(200, &[], ""), None);
    assert_eq!(kind(401, &[], ""), Some(ErrorKind::Rejected));
    assert_eq!(
        kind(
            403,
            &[
                ("x-ratelimit-remaining", "0"),
                ("x-ratelimit-reset", "1700")
            ],
            r#"{"message":"API rate limit exceeded"}"#
        ),
        Some(ErrorKind::RateLimited {
            reset_at: Some(1700)
        })
    );
    assert_eq!(
        kind(429, &[("retry-after", "60")], ""),
        Some(ErrorKind::RateLimited {
            reset_at: Some(1060)
        })
    );
    let sso = classify(
        403,
        &HeaderMap::new(),
        br#"{"message":"Resource protected by organization SAML enforcement."}"#,
        0,
        &web(),
    )
    .map(api_failure)
    .unwrap();
    assert_eq!(sso.kind, ErrorKind::GitHubFailed { http_status: 403 });
    assert!(sso.message.contains("SAML enforcement"), "{}", sso.message);
    assert_eq!(
        kind(502, &[], "<html>"),
        Some(ErrorKind::GitHubFailed { http_status: 502 })
    );
}

#[test]
fn sso_links_lead_only_to_the_github_that_asked() {
    let sso = |url: &str, web: &str| {
        sso_url(
            &headers(&[("x-github-sso", &format!("required; url={url}"))]),
            &Url::parse(web).unwrap(),
        )
    };
    let github = "https://github.com/orgs/acme/sso?authorization_request=1";
    assert_eq!(sso(github, "https://github.com/").as_deref(), Some(github));
    let enterprise = "https://ghe.example.com/orgs/acme/sso";
    assert_eq!(
        sso(enterprise, "https://ghe.example.com/").as_deref(),
        Some(enterprise)
    );
    assert_eq!(sso(enterprise, "https://github.com/"), None);
    assert_eq!(sso(github, "https://ghe.example.com/"), None);
    assert_eq!(
        sso(
            "http://ghe.example.com/orgs/acme/sso",
            "https://ghe.example.com/"
        ),
        None
    );
}
