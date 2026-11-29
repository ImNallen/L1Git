use super::*;

#[test]
fn api_base_rejects_plain_http_off_loopback() {
    for refused in [
        "http://api.github.com/",
        "https://user:pw@api.github.com/",
        "https://api.github.com/?x=1",
        "ftp://api.github.com/",
        "api.github.com",
    ] {
        assert!(ApiBase::parse(refused).is_err(), "{refused}");
    }
    assert_eq!(
        ApiBase::parse("http://127.0.0.1:1234").unwrap().as_str(),
        "http://127.0.0.1:1234/"
    );
    assert_eq!(
        ApiBase::parse("https://ghe.example.com/api/v3")
            .unwrap()
            .as_str(),
        "https://ghe.example.com/api/v3/"
    );
    assert!(Endpoints::loopback("http://[::1]:80/").is_ok());
    assert!(Endpoints::loopback("https://api.github.com/").is_err());
    let stored: Result<ApiBase, _> = serde_json::from_str(r#""http://example.com/""#);
    assert!(
        stored.is_err(),
        "a saved record cannot name plain http either"
    );
}

#[test]
fn enterprise_urls_name_a_server_alone() {
    let parse = |raw: &str| EnterpriseUrl::parse(raw, false);
    for (raw, display, name, authority) in [
        (
            "https://ghe.example.com",
            "https://ghe.example.com",
            "ghe.example.com",
            "ghe.example.com",
        ),
        (
            "https://ghe.example.com/",
            "https://ghe.example.com",
            "ghe.example.com",
            "ghe.example.com",
        ),
        (
            "  https://GHE.Example.COM/ ",
            "https://ghe.example.com",
            "ghe.example.com",
            "ghe.example.com",
        ),
        (
            "ghe.example.com",
            "https://ghe.example.com",
            "ghe.example.com",
            "ghe.example.com",
        ),
        (
            "https://ghe.example.com:443",
            "https://ghe.example.com",
            "ghe.example.com",
            "ghe.example.com",
        ),
        (
            "https://ghe.example.com:8443/",
            "https://ghe.example.com:8443",
            "ghe.example.com",
            "ghe.example.com:8443",
        ),
        (
            "ghe.example.com:8443",
            "https://ghe.example.com:8443",
            "ghe.example.com",
            "ghe.example.com:8443",
        ),
        (
            "https://10.0.0.5",
            "https://10.0.0.5",
            "10.0.0.5",
            "10.0.0.5",
        ),
        (
            "https://github.example.com",
            "https://github.example.com",
            "github.example.com",
            "github.example.com",
        ),
        (
            "https://github.com.evil",
            "https://github.com.evil",
            "github.com.evil",
            "github.com.evil",
        ),
    ] {
        let url = parse(raw).unwrap_or_else(|error| panic!("{raw}: {error}"));
        assert_eq!(url.display(), display, "{raw}");
        assert_eq!(url.name().as_str(), name, "{raw}");
        assert_eq!(url.authority(), authority, "{raw}");
    }
    for refused in [
        "",
        "http://ghe.example.com",
        "ftp://ghe.example.com",
        "https://user@ghe.example.com",
        "https://user:pw@ghe.example.com",
        "https://ghe.example.com/api/v3",
        "https://ghe.example.com/org",
        "https://ghe.example.com/?x=1",
        "https://ghe.example.com/#top",
        "https://[::1]/",
        "https://github.com",
        "https://GitHub.com/",
        "github.com",
        "https://www.github.com",
        "https://api.github.com/",
        "https://gist.github.com",
        "https://github.com.",
        "https://ghe.example.com.",
        "https://nul.example.com",
        "https://acme.ghe.com",
        "http://127.0.0.1:8080/",
    ] {
        assert!(parse(refused).is_err(), "{refused}");
    }
    let fixture = EnterpriseUrl::parse("http://127.0.0.1:8080/", true).unwrap();
    assert_eq!(fixture.name().as_str(), "127.0.0.1");
    assert_eq!(fixture.authority(), "127.0.0.1:8080");
    assert!(
        EnterpriseUrl::parse("http://ghe.example.com", true).is_err(),
        "plain http reaches only a loopback fixture"
    );
}

#[test]
fn endpoints_for_github_com_and_an_enterprise_server() {
    let urls = |endpoints: &Endpoints| {
        (
            endpoints.api().as_str().to_owned(),
            endpoints.graphql().to_string(),
            endpoints.web().to_string(),
        )
    };
    assert_eq!(
        urls(&Endpoints::github_com()),
        (
            "https://api.github.com/".to_owned(),
            "https://api.github.com/graphql".to_owned(),
            "https://github.com/".to_owned(),
        )
    );
    let server = EnterpriseUrl::parse("https://ghe.example.com", false).unwrap();
    assert_eq!(
        urls(&Endpoints::enterprise(&server)),
        (
            "https://ghe.example.com/api/v3/".to_owned(),
            "https://ghe.example.com/api/graphql".to_owned(),
            "https://ghe.example.com/".to_owned(),
        )
    );
    let ported = EnterpriseUrl::parse("https://ghe.example.com:8443", false).unwrap();
    assert_eq!(
        urls(&Endpoints::enterprise(&ported)).1,
        "https://ghe.example.com:8443/api/graphql"
    );
}

#[test]
fn host_names_are_lowercase_names_without_ports() {
    let name = |raw: &str| HostName::try_from(raw.to_owned()).map(|name| name.0);
    assert_eq!(name("GitHub.com").as_deref(), Ok("github.com"));
    assert_eq!(name("127.0.0.1").as_deref(), Ok("127.0.0.1"));
    assert_eq!(name("console.corp").as_deref(), Ok("console.corp"));
    assert_eq!(name("com10.corp").as_deref(), Ok("com10.corp"));
    for refused in [
        "",
        "github.com:443",
        "a b",
        "-x",
        ".x",
        "https://github.com",
        "[::1]",
        "ghe.corp.",
        "ghe..corp",
        "con",
        "COM1.corp",
        "lpt9",
    ] {
        assert!(name(refused).is_err(), "{refused}");
    }
}

#[test]
fn logins_cannot_be_flags_and_compare_without_case() {
    let login = |raw: &str| Login::try_from(raw.to_owned());
    assert!(login("-x").is_err());
    assert!(login("").is_err());
    assert!(login("octo cat").is_err());
    assert!(
        login("octo_acme").is_ok(),
        "managed-user logins have an underscore"
    );
    assert_eq!(login("Octo").unwrap(), login("octo").unwrap());
}
