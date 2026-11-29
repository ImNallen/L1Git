use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct ApiBase(pub(super) Url);

impl ApiBase {
    pub(crate) fn parse(raw: &str) -> Result<ApiBase, String> {
        let mut url = Url::parse(raw).map_err(|_| format!("{raw} is not a web address."))?;
        if url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(format!(
                "{raw} must be a plain address, without a user name, password, query or fragment."
            ));
        }
        match url.scheme() {
            "https" => {}
            "http" if loopback(&url) => {}
            _ => return Err(format!("{raw} must use https.")),
        }
        if !url.path().ends_with('/') {
            let path = format!("{}/", url.path());
            url.set_path(&path);
        }
        Ok(ApiBase(url))
    }

    pub(crate) fn is_loopback(&self) -> bool {
        loopback(&self.0)
    }

    pub(crate) fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

fn loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

impl TryFrom<String> for ApiBase {
    type Error = String;

    fn try_from(value: String) -> Result<ApiBase, String> {
        ApiBase::parse(&value)
    }
}

impl From<ApiBase> for String {
    fn from(api: ApiBase) -> String {
        api.0.into()
    }
}

/// Where one GitHub takes requests: github.com, a GitHub Enterprise Server,
/// or a loopback fixture.
#[derive(Clone, Debug)]
pub struct Endpoints {
    api: ApiBase,
    graphql: Url,
    web: Url,
}

impl Endpoints {
    pub fn github_com() -> Endpoints {
        Endpoints {
            api: ApiBase::parse("https://api.github.com/").expect("a fixed https address"),
            graphql: Url::parse("https://api.github.com/graphql").expect("a fixed https address"),
            web: Url::parse("https://github.com/").expect("a fixed https address"),
        }
    }

    /// For fixture servers, which serve the API and the browser sign-in from
    /// one address. Refuses every address that is not loopback.
    pub fn loopback(api: &str) -> Result<Endpoints, String> {
        let api = ApiBase::parse(api)?;
        if !api.is_loopback() {
            return Err(format!(
                "{} is not a loopback address. Use one such as http://127.0.0.1:8080/.",
                api.as_str()
            ));
        }
        Ok(Endpoints {
            graphql: api.0.join("graphql").expect("a base address takes a path"),
            web: api.0.clone(),
            api,
        })
    }

    /// A GitHub Enterprise Server answers its REST API under `/api/v3/` and
    /// GraphQL at `/api/graphql`.
    pub(crate) fn enterprise(server: &EnterpriseUrl) -> Endpoints {
        let web = server.0.clone();
        let join = |path: &str| web.join(path).expect("a server address takes a path");
        Endpoints {
            api: ApiBase(join("api/v3/")),
            graphql: join("api/graphql"),
            web,
        }
    }

    pub(crate) fn api(&self) -> &ApiBase {
        &self.api
    }

    pub(crate) fn graphql(&self) -> &Url {
        &self.graphql
    }

    pub(crate) fn web(&self) -> &Url {
        &self.web
    }
}

/// A GitHub's name as remotes and the webview give it: the lowercase
/// hostname, without a port.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct HostName(String);

impl HostName {
    pub(crate) fn github_com() -> HostName {
        HostName("github.com".to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for HostName {
    type Error = String;

    fn try_from(value: String) -> Result<HostName, String> {
        let name = value.to_ascii_lowercase();
        let valid = (1..=253).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
            && !name.starts_with(['.', '-'])
            && !name.ends_with('.')
            && !name.contains("..")
            && !windows_reserved(&name);
        if valid {
            Ok(HostName(name))
        } else {
            Err(format!("{value:?} is not a host name."))
        }
    }
}

/// Each name is a folder under `hosts`, and Windows refuses a folder named
/// for a device, with or without an extension.
fn windows_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    matches!(stem, "con" | "prn" | "aux" | "nul")
        || ["com", "lpt"].iter().any(|device| {
            stem.strip_prefix(device)
                .is_some_and(|digit| digit.len() == 1 && digit.as_bytes()[0].is_ascii_digit())
        })
}

impl From<HostName> for String {
    fn from(name: HostName) -> String {
        name.0
    }
}

impl std::fmt::Display for HostName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The address of a GitHub Enterprise Server, as `https://host[:port]/`. It
/// names the server alone: no path, user, query or fragment.
#[derive(Clone, Debug)]
pub(crate) struct EnterpriseUrl(Url);

impl EnterpriseUrl {
    /// `loopback` lets plain http reach a loopback fixture, for tests and the
    /// development bridge only. A bare host name means https.
    pub(crate) fn parse(raw: &str, loopback: bool) -> Result<EnterpriseUrl, String> {
        let raw = raw.trim();
        let example = "Enter the server's address, such as https://github.example.com.";
        let written = if raw.contains("://") {
            raw.to_owned()
        } else {
            format!("https://{raw}")
        };
        let url =
            Url::parse(&written).map_err(|_| format!("{raw:?} is not a web address. {example}"))?;
        match url.scheme() {
            "https" => {}
            "http" if loopback && self::loopback(&url) => {}
            _ => return Err(format!("{raw} must use https. {example}")),
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(format!(
                "Leave the user name and password out of the address. {example}"
            ));
        }
        if url.query().is_some() || url.fragment().is_some() || url.path() != "/" {
            return Err(format!(
                "Enter the server's address alone, without a path. {example}"
            ));
        }
        let host = match url.host() {
            Some(url::Host::Domain(name)) => name.to_owned(),
            Some(url::Host::Ipv4(ip)) => ip.to_string(),
            _ => {
                return Err(format!(
                    "Enter the server's name or IPv4 address. {example}"
                ));
            }
        };
        if host == "github.com" || host.ends_with(".github.com") {
            return Err(
                "github.com is always in Hosts. Add a GitHub Enterprise Server here.".to_owned(),
            );
        }
        if host == "ghe.com" || host.ends_with(".ghe.com") {
            return Err("L1 Git does not reach GitHub Enterprise Cloud with data residency on GHE.com yet. Add a GitHub Enterprise Server here.".to_owned());
        }
        HostName::try_from(host)
            .map_err(|_| format!("{raw:?} is not a server address. {example}"))?;
        Ok(EnterpriseUrl(url))
    }

    pub(crate) fn name(&self) -> HostName {
        HostName::try_from(self.0.host_str().unwrap_or_default().to_owned())
            .expect("parse checked the host")
    }

    /// The host and a port that is not the scheme's own, as gh's `--hostname`
    /// takes them.
    pub(crate) fn authority(&self) -> String {
        match self.0.port() {
            Some(port) => format!("{}:{port}", self.name()),
            None => self.name().0,
        }
    }

    /// Without the trailing slash, as a person writes it.
    pub(crate) fn display(&self) -> String {
        self.0.as_str().trim_end_matches('/').to_owned()
    }
}

/// A GitHub login. It starts with a letter or digit, so it can never be read
/// as a gh flag. Compared without regard to case, as GitHub does.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Login(String);

impl Login {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Login {
    type Error = String;

    fn try_from(value: String) -> Result<Login, String> {
        let mut chars = value.chars();
        let valid = value.len() <= 100
            && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if valid {
            Ok(Login(value))
        } else {
            Err(format!("{value:?} is not a GitHub login."))
        }
    }
}

impl From<Login> for String {
    fn from(login: Login) -> String {
        login.0
    }
}

impl PartialEq for Login {
    fn eq(&self, other: &Login) -> bool {
        self.0.eq_ignore_ascii_case(&other.0)
    }
}

impl Eq for Login {}

impl std::fmt::Display for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests;
