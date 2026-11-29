use std::io::Read;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use reqwest::blocking::{Client, RequestBuilder, Response};
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap};
use reqwest::redirect::Policy;
use rustls_platform_verifier::BuilderVerifierExt;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::Host;
use crate::state::{CommitId, unix_secs};
use crate::vault::{Token, keychain};
use crate::wire::{Access, EndReason, ErrorKind, Failure, Method};

/// The largest answer measured is 140 KB, for a busy pull request.
const BODY_CAP: u64 = 8 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct ApiBase(Url);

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

pub(crate) struct Account {
    pub(crate) login: Login,
    pub(crate) id: u64,
}

pub(crate) struct Verified {
    token: Token,
    account: Account,
    access: Access,
    method: Method,
}

impl Verified {
    pub(crate) fn login(&self) -> &Login {
        &self.account.login
    }

    pub(crate) fn into_parts(self) -> (Token, Account, Access, Method) {
        (self.token, self.account, self.access, self.method)
    }

    #[cfg(all(test, unix))]
    pub(crate) fn assume(token: &str, login: &str, id: u64, access: Access) -> Verified {
        Verified {
            token: Token::parse(token).unwrap(),
            account: Account {
                login: Login::try_from(login.to_owned()).unwrap(),
                id,
            },
            access,
            method: Method::Gh,
        }
    }
}

/// Built on first use, inside the blocking task, because a blocking reqwest
/// client panics when built in an async context.
pub(crate) struct Http {
    https_only: bool,
    client: OnceLock<Client>,
}

impl Http {
    pub(crate) fn new(https_only: bool) -> Http {
        Http {
            https_only,
            client: OnceLock::new(),
        }
    }

    pub(crate) fn client(&self) -> Result<&Client, Failure> {
        if let Some(client) = self.client.get() {
            return Ok(client);
        }
        let client = build(self.https_only).ok_or_else(|| {
            Failure::new(
                ErrorKind::Unreachable,
                "L1 Git could not set up a secure connection to GitHub. Restart L1 Git, then try again.",
            )
        })?;
        Ok(self.client.get_or_init(|| client))
    }
}

/// Names ring explicitly instead of installing a process-wide rustls provider,
/// which the updater decides on its own.
fn build(https_only: bool) -> Option<Client> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .ok()?
        .with_platform_verifier()
        .ok()?
        .with_no_client_auth();
    Client::builder()
        .tls_backend_preconfigured(tls)
        .user_agent(concat!("L1Git/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .redirect(Policy::none())
        .https_only(https_only)
        .build()
        .ok()
}

pub(crate) struct GitHub<'a> {
    pub(crate) http: &'a Client,
    endpoints: &'a Endpoints,
    token: &'a Token,
    /// The connection the token is from. None for a sign-in that is not one yet.
    connection: Option<(&'a Host, CommitId)>,
}

pub(crate) enum ApiError {
    /// The connection ended or changed, so its token is not to be used again.
    Ended,
    Unauthorized,
    RateLimited {
        reset_at: Option<u64>,
        /// GitHub's secondary limit, on how fast requests come rather than
        /// how many an hour.
        secondary: bool,
    },
    Forbidden {
        message: String,
    },
    Unfinished {
        message: String,
    },
    SsoRequired {
        url: String,
    },
    NotFound {
        what: String,
    },
    TooLarge,
    Status(u16),
    /// No connection opened, so nothing was sent.
    Unreachable,
    /// The request may have left this machine, and no answer came back.
    Unanswered,
    Unexpected,
}

pub(crate) fn read_body(response: Response) -> Result<Vec<u8>, ApiError> {
    let mut body = Vec::new();
    response
        .take(BODY_CAP + 1)
        .read_to_end(&mut body)
        .map_err(|_| ApiError::Unanswered)?;
    if body.len() as u64 > BODY_CAP {
        return Err(ApiError::TooLarge);
    }
    Ok(body)
}

/// Only a failure to connect, or a request reqwest refused to build, proves
/// nothing left. Any other failure, a timeout included, may come after GitHub
/// had the request.
pub(crate) fn reaching(error: &reqwest::Error) -> ApiError {
    if error.is_connect() || error.is_builder() {
        ApiError::Unreachable
    } else {
        ApiError::Unanswered
    }
}

impl GitHub<'_> {
    pub(crate) fn url(&self, path: &str) -> Result<Url, ApiError> {
        self.endpoints
            .api()
            .0
            .join(path)
            .map_err(|_| ApiError::Unexpected)
    }

    pub(crate) fn graphql_url(&self) -> Url {
        self.endpoints.graphql().clone()
    }

    /// Where this GitHub's single sign-on links lead.
    pub(crate) fn web(&self) -> &Url {
        self.endpoints.web()
    }

    /// `Ended` promises nothing was sent, so the generation check must stay
    /// before `send()`.
    pub(crate) fn send(&self, request: RequestBuilder) -> Result<(HeaderMap, Vec<u8>), ApiError> {
        if let Some((host, generation)) = self.connection
            && host.generation() != Some(generation)
        {
            return Err(ApiError::Ended);
        }
        let response = request
            .header(AUTHORIZATION, self.token.authorization())
            .send()
            .map_err(|error| reaching(&error))?;
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let body = read_body(response);
        let seen = body.as_deref().unwrap_or_default();
        match classify(status, &headers, seen, unix_secs(), self.web()) {
            Some(error) => Err(error),
            None => Ok((headers, body?)),
        }
    }

    /// For GitHub's 401 to this token. It forgets the connection, as a read
    /// does.
    pub(crate) fn signed_out(&self) -> Failure {
        match self.connection {
            Some((host, generation)) => host.revoked(generation),
            None => api_failure(ApiError::Unauthorized),
        }
    }

    fn get(&self, path: &str) -> Result<(HeaderMap, Vec<u8>), ApiError> {
        self.send(
            self.http
                .get(self.url(path)?)
                .header(ACCEPT, "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28"),
        )
    }

    pub(crate) fn user(&self) -> Result<(Account, Access), ApiError> {
        #[derive(Deserialize)]
        struct User {
            login: Login,
            id: u64,
        }
        let (headers, body) = self.get("user")?;
        let user: User = serde_json::from_slice(&body).map_err(|_| ApiError::Unexpected)?;
        let scopes = headers
            .get("x-oauth-scopes")
            .and_then(|value| value.to_str().ok());
        Ok((
            Account {
                login: user.login,
                id: user.id,
            },
            Access::from_scopes(scopes),
        ))
    }
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
}

fn retry_after(headers: &HeaderMap) -> Option<u64> {
    header(headers, "retry-after").and_then(|value| value.parse().ok())
}

pub(crate) fn reset_at(headers: &HeaderMap, now: u64) -> Option<u64> {
    retry_after(headers)
        .map(|after| now.saturating_add(after))
        .or_else(|| header(headers, "x-ratelimit-reset").and_then(|value| value.parse().ok()))
}

/// Where the user authorizes a token for an organization's single sign-on. The
/// window offers it as a link, so it has to lead to the GitHub at `web`.
pub(crate) fn sso_url(headers: &HeaderMap, web: &Url) -> Option<String> {
    let url = header(headers, "x-github-sso")?.strip_prefix("required; url=")?;
    let url = Url::parse(url).ok()?;
    (url.scheme() == web.scheme() && url.origin() == web.origin()).then(|| url.into())
}

fn classify(
    status: u16,
    headers: &HeaderMap,
    body: &[u8],
    now: u64,
    web: &Url,
) -> Option<ApiError> {
    let limited = status == 429
        || retry_after(headers).is_some()
        || header(headers, "x-ratelimit-remaining") == Some("0");
    match status {
        200..=299 => None,
        401 => Some(ApiError::Unauthorized),
        403 | 429 if limited => Some(ApiError::RateLimited {
            reset_at: reset_at(headers, now),
            secondary: header(headers, "x-ratelimit-remaining") != Some("0"),
        }),
        403 => {
            #[derive(Deserialize)]
            struct Refusal {
                message: String,
            }
            if let Some(url) = sso_url(headers, web) {
                return Some(ApiError::SsoRequired { url });
            }
            let message = serde_json::from_slice::<Refusal>(body)
                .map(|refusal| refusal.message)
                .unwrap_or_else(|_| "GitHub refused the request.".to_owned());
            Some(ApiError::Forbidden { message })
        }
        _ => Some(ApiError::Status(status)),
    }
}

pub(crate) fn verify(
    http: &Client,
    endpoints: &Endpoints,
    method: Method,
    token: Token,
) -> Result<Verified, ApiError> {
    let (account, access) = GitHub {
        http,
        endpoints,
        token: &token,
        connection: None,
    }
    .user()?;
    Ok(Verified {
        token,
        account,
        access,
        method,
    })
}

#[derive(Debug)]
pub(crate) struct Fetched<T> {
    pub(crate) value: T,
    pub(crate) generation: CommitId,
}

impl Host {
    fn generation(&self) -> Option<CommitId> {
        self.connection().map(|(generation, _)| generation)
    }

    /// Read together, so a login checked here is the one `generation` signs in.
    pub(crate) fn connection(&self) -> Option<(CommitId, Login)> {
        let state = self.lock();
        let connection = state.saved.get(self.endpoints.api())?;
        Some((connection.generation, connection.login().clone()))
    }

    pub(crate) fn with_github<T>(
        &self,
        read: impl FnOnce(&GitHub<'_>) -> Result<T, ApiError>,
    ) -> Result<Fetched<T>, Failure> {
        let generation = self.generation().ok_or_else(|| {
            Failure::new(
                ErrorKind::NotConnected,
                "L1 Git is not connected to GitHub. Sign in from Settings › Hosts.",
            )
        })?;
        match self.as_connection(generation, read)? {
            Ok(value) => Ok(Fetched { value, generation }),
            Err(ApiError::Unauthorized) => Err(self.revoked(generation)),
            Err(error) => Err(api_failure(error)),
        }
    }

    /// Calls GitHub as connection `generation`, with its token read now.
    pub(crate) fn as_connection<T>(
        &self,
        generation: CommitId,
        call: impl FnOnce(&GitHub<'_>) -> T,
    ) -> Result<T, Failure> {
        let api = self.endpoints.api();
        let Some(token) = self.vault.read(api).map_err(keychain)? else {
            self.forget(&self.lock_writes(), generation, EndReason::TokenMissing);
            return Err(Failure::new(
                ErrorKind::SignedOut,
                "L1 Git's GitHub sign-in is no longer in the system keychain. Sign in again in Settings › Hosts.",
            ));
        };
        Ok(call(&GitHub {
            http: self.http.client()?,
            endpoints: &self.endpoints,
            token: &token,
            connection: Some((self, generation)),
        }))
    }

    /// For GitHub's 401 to connection `generation`'s token.
    pub(crate) fn revoked(&self, generation: CommitId) -> Failure {
        self.forget(&self.lock_writes(), generation, EndReason::Revoked);
        Failure::new(
            ErrorKind::SignedOut,
            "GitHub no longer accepts L1 Git's sign-in. Sign in again in Settings › Hosts.",
        )
    }
}

pub(crate) fn api_failure(error: ApiError) -> Failure {
    match error {
        ApiError::Ended => Failure::new(
            ErrorKind::Interrupted,
            "L1 Git's GitHub sign-in changed before GitHub answered. Try again.",
        ),
        ApiError::Unauthorized => Failure::new(
            ErrorKind::Rejected,
            "GitHub did not accept the GitHub CLI's sign-in. Run gh auth login, then try again.",
        ),
        ApiError::RateLimited {
            reset_at,
            secondary,
        } => {
            let wait = match reset_at.map(|at| at.saturating_sub(unix_secs()).div_ceil(60).max(1)) {
                Some(1) => "Try again in a minute.".to_owned(),
                Some(minutes) => format!("Try again in {minutes} minutes."),
                None => "Try again in a few minutes.".to_owned(),
            };
            let why = if secondary {
                "GitHub asked L1 Git to slow down, because this account sent many requests in a short time."
            } else {
                "GitHub's rate limit for your account is used up."
            };
            Failure::new(ErrorKind::RateLimited { reset_at }, format!("{why} {wait}"))
        }
        ApiError::Forbidden { message } => Failure::new(
            ErrorKind::GitHubFailed { http_status: 403 },
            format!("GitHub refused the request: {message}"),
        ),
        ApiError::Unfinished { message } => Failure::new(
            ErrorKind::GitHubFailed { http_status: 200 },
            format!("GitHub could not finish the request: {message}"),
        ),
        ApiError::SsoRequired { url } => Failure::new(
            ErrorKind::SsoRequired { url },
            "This organization requires single sign-on. Authorize L1 Git's sign-in on GitHub, then try again.",
        ),
        ApiError::NotFound { what } => Failure::new(
            ErrorKind::NotFound,
            format!(
                "L1 Git can't find {what} on GitHub. It may be gone, or this sign-in may not be able to read it. Check the account in Settings › Hosts."
            ),
        ),
        ApiError::TooLarge => Failure::new(
            ErrorKind::GitHubFailed { http_status: 200 },
            "GitHub's answer is too large for L1 Git to read. Open it on GitHub instead.",
        ),
        ApiError::Status(code) => Failure::new(
            ErrorKind::GitHubFailed { http_status: code },
            format!("GitHub answered with an error (HTTP {code}). Try again later."),
        ),
        ApiError::Unreachable => Failure::new(
            ErrorKind::Unreachable,
            "L1 Git could not reach GitHub. Check your connection, then try again.",
        ),
        ApiError::Unanswered => Failure::new(
            ErrorKind::Unanswered,
            "L1 Git sent the request to GitHub and no answer came back. Check your connection.",
        ),
        ApiError::Unexpected => Failure::new(
            ErrorKind::GitHubFailed { http_status: 200 },
            "GitHub sent an answer L1 Git did not understand. Try again later.",
        ),
    }
}

#[cfg(test)]
mod tests {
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
}
