//! Connection options.

use std::borrow::Cow;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use url::Url;

use crate::buffer_pool::{BufferPool, GLOBAL_BUFFER_POOL};
use crate::conversion::TypeRegistry;
use crate::error::Error;
use crate::type_registry::EMPTY_TYPE_REGISTRY;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TlsMode {
    /// accept any auth method provided by the server
    #[default]
    Insecure,
    /// verifies the server cert and the trust chain
    Pki,
    /// reject all auth methods except SCRAM-PLUS
    ChannelBinding,
    /// pki + channel binding
    Hardened,
}

impl TlsMode {
    #[cfg(test)]
    pub(crate) const ALL: [Self; 4] = [
        Self::Insecure,
        Self::Pki,
        Self::ChannelBinding,
        Self::Hardened,
    ];

    pub(crate) fn requires_tls(self) -> bool {
        self != Self::Insecure
    }

    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    pub(crate) fn requires_certificate_verification(self) -> bool {
        matches!(self, Self::Pki | Self::Hardened)
    }

    pub(crate) fn requires_channel_binding(self) -> bool {
        matches!(self, Self::ChannelBinding | Self::Hardened)
    }
}

impl FromStr for TlsMode {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "insecure" => Ok(Self::Insecure),
            "pki" => Ok(Self::Pki),
            "channel-binding" | "channelbinding" => Ok(Self::ChannelBinding),
            "hardened" => Ok(Self::Hardened),
            _ => Err(Error::InvalidOpts(format!(
                "Invalid tls_mode: expected one of ['insecure', 'pki', 'channel-binding', 'hardened'], got {}",
                value
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientTimeout {
    pub async_startup: Option<Duration>,
    pub async_query: Option<Duration>,
    pub tcp_connect_ms: Option<u32>,
    pub socket_read_ms: Option<u32>,
    pub socket_write_ms: Option<u32>,
    pub tcp_keepalive_idle_secs: u32,
    pub tcp_keepalive_interval_secs: u32,
    pub tcp_keepalive_count: u32,
    pub pool_get: Option<Duration>,
}

impl Default for ClientTimeout {
    fn default() -> Self {
        Self {
            async_startup: Some(Duration::from_secs(5)),
            async_query: Some(Duration::from_secs(5)),
            tcp_connect_ms: None,
            socket_read_ms: None,
            socket_write_ms: None,
            tcp_keepalive_idle_secs: 1,
            tcp_keepalive_interval_secs: 1,
            tcp_keepalive_count: 5,
            pool_get: Some(Duration::from_secs(30)),
        }
    }
}

/// Connection options for PostgreSQL.
#[derive(derive_more::Debug, Clone)]
pub struct Opts {
    /// Hostname or IP address.
    ///
    /// Default: `""`
    pub host: String,

    /// Port number for the PostgreSQL server.
    ///
    /// Default: `5432`
    pub port: u16,

    /// Unix socket path.
    ///
    /// Default: `None`
    pub socket: Option<String>,

    /// Username for authentication.
    ///
    /// Default: `""`
    pub user: String,

    /// Database name to use.
    ///
    /// Default: `None`
    pub database: Option<String>,

    /// Password for authentication.
    ///
    /// Default: `None`
    #[debug("{}", if password.is_some() { "Some(***)" } else { "None" })]
    pub password: Option<Vec<u8>>,

    #[debug("{}", if password_fn.is_some() { "Some(..)" } else { "None" })]
    pub password_fn: Option<Arc<dyn Fn() -> Result<Vec<u8>, Error> + Send + Sync>>,

    #[debug("{}", if oauth_bearer_token_fn.is_some() { "Some(..)" } else { "None" })]
    pub oauth_bearer_token_fn:
        Option<Arc<dyn Fn() -> Result<Cow<'static, str>, Error> + Send + Sync>>,

    #[debug("{}", if oauth_discovery_fn.is_some() { "Some(..)" } else { "None" })]
    pub oauth_discovery_fn: Option<Arc<dyn Fn(&str) + Send + Sync>>,

    /// Application name to report to the server.
    ///
    /// Default: `None`
    pub application_name: Option<String>,

    /// Default: `TlsMode::Insecure`
    pub tls_mode: TlsMode,

    /// rustls client config for TLS connections.
    ///
    /// Set this to trust a private CA or to present a client certificate.
    /// Build the config with [`crate::rustls`] so that the rustls versions match,
    /// and with the aws-lc-rs provider, which this crate uses:
    ///
    /// ```no_run
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use std::sync::Arc;
    /// use zero_postgres::rustls::pki_types::{pem::PemObject, CertificateDer};
    /// use zero_postgres::rustls::{crypto::aws_lc_rs, ClientConfig, RootCertStore};
    ///
    /// let mut roots = RootCertStore::empty();
    /// for cert in CertificateDer::pem_file_iter("/etc/myapp/db-ca.pem")? {
    ///     roots.add(cert?)?;
    /// }
    /// let config = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
    ///     .with_safe_default_protocol_versions()?
    ///     .with_root_certificates(roots)
    ///     .with_no_client_auth();
    ///
    /// let mut opts = zero_postgres::Opts::default();
    /// opts.tls_mode = zero_postgres::TlsMode::Pki;
    /// opts.tls_config = Some(Arc::new(config));
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// `None` uses the default config for the current `TlsMode`.
    ///
    /// Default: `None`
    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    pub tls_config: Option<Arc<rustls::ClientConfig>>,

    /// Additional connection parameters.
    ///
    /// Default: `[]`
    pub server_params: Vec<(String, String)>,

    /// Maximum number of idle connections in the pool.
    ///
    /// Default: `100`
    pub pool_max_idle_conn: usize,

    /// Maximum number of concurrent connections (None = unlimited).
    ///
    /// Default: `None`
    pub pool_max_concurrency: Option<usize>,

    pub pool_max_lifetime: Option<Duration>,

    pub client_timeout: ClientTimeout,

    /// Buffer pool for reusing buffers across connections.
    ///
    /// Default: `GLOBAL_BUFFER_POOL`
    pub buffer_pool: Arc<BufferPool>,

    #[debug("..")]
    pub type_registry: Arc<TypeRegistry>,
}

impl Opts {
    pub(crate) fn get_password(&self) -> Result<Option<Cow<'_, [u8]>>, Error> {
        if let Some(password_fn) = &self.password_fn {
            return password_fn().map(|password| Some(Cow::Owned(password)));
        }
        Ok(self.password.as_deref().map(Cow::Borrowed))
    }

    pub(crate) fn tcp_keepalive(&self) -> Result<socket2::TcpKeepalive, Error> {
        if self.client_timeout.tcp_keepalive_idle_secs == 0
            || self.client_timeout.tcp_keepalive_interval_secs == 0
            || self.client_timeout.tcp_keepalive_count == 0
        {
            return Err(Error::InvalidOpts(format!(
                "tcp_keepalive_idle_secs, tcp_keepalive_interval_secs and tcp_keepalive_count must be at least 1, got {}, {}, {}",
                self.client_timeout.tcp_keepalive_idle_secs,
                self.client_timeout.tcp_keepalive_interval_secs,
                self.client_timeout.tcp_keepalive_count
            )));
        }
        let keepalive = socket2::TcpKeepalive::new().with_time(Duration::from_secs(u64::from(
            self.client_timeout.tcp_keepalive_idle_secs,
        )));
        #[cfg(any(
            target_os = "android",
            target_os = "dragonfly",
            target_os = "freebsd",
            target_os = "illumos",
            target_os = "ios",
            target_os = "linux",
            target_os = "macos",
            target_os = "netbsd",
            target_os = "windows",
        ))]
        let keepalive = keepalive
            .with_interval(Duration::from_secs(u64::from(
                self.client_timeout.tcp_keepalive_interval_secs,
            )))
            .with_retries(self.client_timeout.tcp_keepalive_count);
        Ok(keepalive)
    }
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 5432,
            socket: None,
            user: String::new(),
            database: None,
            password: None,
            password_fn: None,
            oauth_bearer_token_fn: None,
            oauth_discovery_fn: None,
            application_name: None,
            tls_mode: TlsMode::Insecure,
            #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
            tls_config: None,
            server_params: Vec::new(),
            pool_max_idle_conn: 100,
            pool_max_concurrency: None,
            pool_max_lifetime: None,
            client_timeout: ClientTimeout::default(),
            buffer_pool: Arc::clone(&GLOBAL_BUFFER_POOL),
            type_registry: Arc::clone(&EMPTY_TYPE_REGISTRY),
        }
    }
}

impl TryFrom<&Url> for Opts {
    type Error = Error;

    /// Parse a PostgreSQL connection URL.
    ///
    /// Format: `(pg|postgres|postgresql)://[user[:password]@]host[:port][/database][?param1=value1&param2=value2&..]`
    ///
    /// The user, password and database are percent-decoded, so characters such as
    /// `/`, `#` and `?` can be written as `%2F`, `%23` and `%3F`. A literal `%`
    /// followed by two hex digits must be written as `%25`.
    ///
    /// Supported query parameters:
    /// - `socket`: full path of the Unix socket file, such as `/var/run/postgresql/.s.PGSQL.5432`
    /// - `user`: username
    /// - `password`: password
    /// - `tls_mode`: `insecure`, `pki`, `channel-binding`, `hardened`
    /// - `application_name`: application name
    /// - `pool_max_idle_conn`: maximum idle connections (>=0)
    /// - `pool_max_concurrency`: maximum concurrent connections (>0)
    /// - `pool_max_lifetime`: maximum age of a pooled connection (seconds such as `1800` or `0.5`, `0` for no limit)
    /// - `client_timeout.async_startup`: timeout for connecting on tokio and compio (seconds such as `5` or `0.5`, `0` for no timeout)
    /// - `client_timeout.async_query`: timeout for a query on tokio and compio (seconds such as `5` or `0.5`, `0` for no timeout)
    /// - `client_timeout.pool_get`: timeout for `Pool::get` (seconds such as `30` or `0.5`, `0` for no timeout)
    /// - `client_timeout.tcp_connect_ms`: timeout for each TCP connection attempt (`0` for no timeout)
    /// - `client_timeout.socket_read_ms`: timeout for each socket read (`0` for no timeout)
    /// - `client_timeout.socket_write_ms`: timeout for each socket write (`0` for no timeout)
    /// - `client_timeout.tcp_keepalive_idle_secs`: idle time before the first keepalive probe (>0)
    /// - `client_timeout.tcp_keepalive_interval_secs`: time between keepalive probes (>0)
    /// - `client_timeout.tcp_keepalive_count`: unanswered keepalive probes before the connection is closed (>0)
    /// - `server_params.<name>`: sent to the server as `<name>` when connecting, such as `server_params.statement_timeout=30s`
    ///
    /// Any other query parameter returns [`Error::InvalidOpts`].
    fn try_from(url: &Url) -> Result<Self, Self::Error> {
        if !["pg", "postgres", "postgresql"].contains(&url.scheme()) {
            return Err(Error::InvalidOpts(format!(
                "Invalid scheme: expected 'pg://', 'postgres://', or 'postgresql://', got '{}://'",
                url.scheme()
            )));
        }

        let mut opts = Opts {
            host: url
                .host_str()
                .unwrap_or("localhost")
                .trim_matches(['[', ']'])
                .to_string(),
            port: url.port().unwrap_or(5432),
            user: percent_decode(url.username())?,
            password: url
                .password()
                .map(|password| percent_encoding::percent_decode_str(password).collect()),
            database: match url.path().strip_prefix('/') {
                Some(s) if !s.is_empty() => Some(percent_decode(s)?),
                _ => None,
            },
            ..Opts::default()
        };

        let raw_values = url
            .query()
            .unwrap_or_default()
            .split('&')
            .filter(|pair| !pair.is_empty())
            .map(|pair| pair.split_once('=').map_or("", |(_, value)| value));

        for ((key, value), raw_value) in url.query_pairs().zip(raw_values) {
            match key.as_ref() {
                "socket" => {
                    opts.socket = Some(percent_decode(raw_value)?);
                }
                "user" => {
                    opts.user = percent_decode(raw_value)?;
                }
                "password" => {
                    opts.password = Some(percent_encoding::percent_decode_str(raw_value).collect());
                }
                "tls_mode" => {
                    opts.tls_mode = value.parse()?;
                }
                "application_name" => {
                    opts.application_name = Some(value.into_owned());
                }
                "pool_max_idle_conn" => {
                    opts.pool_max_idle_conn = value.parse().map_err(|_unhelpful_err| {
                        Error::InvalidOpts(format!("Invalid pool_max_idle_conn: {}", value))
                    })?;
                }
                "pool_max_concurrency" => {
                    opts.pool_max_concurrency = Some(value.parse().map_err(|_unhelpful_err| {
                        Error::InvalidOpts(format!("Invalid pool_max_concurrency: {}", value))
                    })?);
                }
                "pool_max_lifetime" => {
                    opts.pool_max_lifetime = parse_seconds(&key, &value)?;
                }
                "client_timeout.async_startup" => {
                    opts.client_timeout.async_startup = parse_seconds(&key, &value)?;
                }
                "client_timeout.async_query" => {
                    opts.client_timeout.async_query = parse_seconds(&key, &value)?;
                }
                "client_timeout.tcp_connect_ms" => {
                    opts.client_timeout.tcp_connect_ms = parse_milliseconds(&key, &value)?;
                }
                "client_timeout.socket_read_ms" => {
                    opts.client_timeout.socket_read_ms = parse_milliseconds(&key, &value)?;
                }
                "client_timeout.socket_write_ms" => {
                    opts.client_timeout.socket_write_ms = parse_milliseconds(&key, &value)?;
                }
                "client_timeout.pool_get" => {
                    opts.client_timeout.pool_get = parse_seconds(&key, &value)?;
                }
                "client_timeout.tcp_keepalive_idle_secs" => {
                    opts.client_timeout.tcp_keepalive_idle_secs = parse_positive(&key, &value)?;
                }
                "client_timeout.tcp_keepalive_interval_secs" => {
                    opts.client_timeout.tcp_keepalive_interval_secs = parse_positive(&key, &value)?;
                }
                "client_timeout.tcp_keepalive_count" => {
                    opts.client_timeout.tcp_keepalive_count = parse_positive(&key, &value)?;
                }
                name => match name.strip_prefix("server_params.") {
                    Some(server_param) => {
                        opts.server_params
                            .push((server_param.to_owned(), value.into_owned()));
                    }
                    None => {
                        return Err(Error::InvalidOpts(format!(
                            "Unknown URL option `{name}`: if it is a server parameter, write `server_params.{name}`"
                        )));
                    }
                },
            }
        }

        Ok(opts)
    }
}

impl TryFrom<&str> for Opts {
    type Error = Error;

    fn try_from(s: &str) -> Result<Self, Self::Error> {
        let url = Url::parse(s).map_err(|e| Error::InvalidOpts(format!("Invalid URL: {}", e)))?;
        Self::try_from(&url)
    }
}

fn parse_seconds(key: &str, value: &str) -> Result<Option<Duration>, Error> {
    let duration = value
        .parse()
        .ok()
        .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
        .ok_or_else(|| Error::InvalidOpts(format!("Invalid {}: {}", key, value)))?;
    Ok((!duration.is_zero()).then_some(duration))
}

fn parse_milliseconds(key: &str, value: &str) -> Result<Option<u32>, Error> {
    value
        .parse()
        .map(Some)
        .map_err(|_unhelpful_err| Error::InvalidOpts(format!("Invalid {}: {}", key, value)))
}

fn parse_positive(key: &str, value: &str) -> Result<u32, Error> {
    value
        .parse()
        .ok()
        .filter(|parsed| *parsed > 0)
        .ok_or_else(|| Error::InvalidOpts(format!("Invalid {}: {}", key, value)))
}

fn percent_decode(s: &str) -> Result<String, Error> {
    percent_encoding::percent_decode_str(s)
        .decode_utf8()
        .map(|s| s.into_owned())
        .map_err(|e| Error::InvalidOpts(format!("Invalid UTF-8 in URL: {}", e)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_encoded_credentials_and_database() {
        let opts = Opts::try_from("postgres://al%40ice:p%40ss%2Fw%3Frd@localhost/my%20db").unwrap();
        assert_eq!(opts.user.as_str(), "al@ice");
        assert_eq!(opts.password.as_deref(), Some(b"p@ss/w?rd".as_slice()));
        assert_eq!(opts.database.as_deref(), Some("my db"));
    }

    #[test]
    fn strips_brackets_from_ipv6_host() {
        let opts = Opts::try_from("postgres://alice@[::1]:5433/db").unwrap();
        assert_eq!(opts.host, "::1");
        assert_eq!(opts.port, 5433);
    }

    #[test]
    fn decodes_raw_at_sign_in_password() {
        let opts = Opts::try_from("postgres://alice:p@ss@localhost/db").unwrap();
        assert_eq!(opts.password.as_deref(), Some(b"p@ss".as_slice()));
        assert_eq!(opts.host, "localhost");
    }

    #[test]
    fn decodes_non_utf8_password() {
        let opts = Opts::try_from("postgres://alice:pass%A0word@localhost/db").unwrap();
        assert_eq!(opts.password.as_deref(), Some(b"pass\xA0word".as_slice()));
    }

    #[test]
    fn keeps_plain_values() {
        let opts = Opts::try_from("postgres://alice:secret@localhost/db").unwrap();
        assert_eq!(opts.user.as_str(), "alice");
        assert_eq!(opts.password.as_deref(), Some(b"secret".as_slice()));
        assert_eq!(opts.database.as_deref(), Some("db"));
    }

    #[test]
    fn parses_socket_and_credentials_from_query() {
        let opts = Opts::try_from(
            "pg:///db?user=al%40ice&password=p+s%26%A0&&socket=/run/a+b/.s.PGSQL.5432&application_name=my+app",
        )
        .unwrap();
        assert_eq!(opts.user, "al@ice");
        assert_eq!(opts.password.as_deref(), Some(b"p+s&\xA0".as_slice()));
        assert_eq!(opts.socket.as_deref(), Some("/run/a+b/.s.PGSQL.5432"));
        assert_eq!(opts.application_name.as_deref(), Some("my app"));
        assert_eq!(opts.database.as_deref(), Some("db"));
        assert!(opts.server_params.is_empty());
    }

    #[test]
    fn query_credentials_override_userinfo() {
        let opts =
            Opts::try_from("pg://alice:secret@localhost/db?user=bob&password=hunter2").unwrap();
        assert_eq!(opts.user, "bob");
        assert_eq!(opts.password.as_deref(), Some(b"hunter2".as_slice()));
    }

    #[test]
    fn rejects_invalid_utf8_in_query_user_and_socket() {
        Opts::try_from("pg:///db?user=%FF").unwrap_err();
        Opts::try_from("pg:///db?socket=%FF").unwrap_err();
    }

    #[test]
    fn rejects_invalid_utf8() {
        Opts::try_from("postgres://%FF:secret@localhost/db").unwrap_err();
    }

    #[test]
    fn password_fn_debug_shows_presence_only() {
        let without_fn = format!("{:?}", Opts::default());
        assert!(without_fn.contains("password_fn: None"), "{without_fn}");

        let opts = Opts {
            password_fn: Some(Arc::new(|| Ok("secret".into()))),
            ..Opts::default()
        };
        let with_fn = format!("{opts:?}");
        assert!(with_fn.contains("password_fn: Some(..)"), "{with_fn}");
        assert!(!with_fn.contains("secret"), "{with_fn}");
    }

    #[test]
    fn password_debug_shows_presence_only() {
        let without_password = format!("{:?}", Opts::default());
        assert!(
            without_password.contains("password: None"),
            "{without_password}"
        );

        let opts = Opts {
            password: Some("secret".into()),
            ..Opts::default()
        };
        let with_password = format!("{opts:?}");
        assert!(
            with_password.contains("password: Some(***)"),
            "{with_password}"
        );
        assert!(!with_password.contains("secret"), "{with_password}");
    }

    #[test]
    fn oauth_bearer_token_fn_debug_shows_presence_only() {
        let without_fn = format!("{:?}", Opts::default());
        assert!(
            without_fn.contains("oauth_bearer_token_fn: None"),
            "{without_fn}"
        );

        let opts = Opts {
            oauth_bearer_token_fn: Some(Arc::new(|| Ok("secret".into()))),
            ..Opts::default()
        };
        let with_fn = format!("{opts:?}");
        assert!(
            with_fn.contains("oauth_bearer_token_fn: Some(..)"),
            "{with_fn}"
        );
        assert!(!with_fn.contains("secret"), "{with_fn}");
    }

    #[test]
    fn oauth_discovery_fn_debug_shows_presence_only() {
        let without_fn = format!("{:?}", Opts::default());
        assert!(
            without_fn.contains("oauth_discovery_fn: None"),
            "{without_fn}"
        );

        let opts = Opts {
            oauth_discovery_fn: Some(Arc::new(|_| {})),
            ..Opts::default()
        };
        let with_fn = format!("{opts:?}");
        assert!(
            with_fn.contains("oauth_discovery_fn: Some(..)"),
            "{with_fn}"
        );
    }

    #[test]
    fn new_auth_options_default_to_none() {
        let opts = Opts::default();
        assert!(opts.password_fn.is_none());
        assert!(opts.oauth_bearer_token_fn.is_none());
        assert!(opts.oauth_discovery_fn.is_none());
    }

    #[test]
    fn parses_pool_max_lifetime() {
        let max_lifetime = |url: &str| Opts::try_from(url).map(|opts| opts.pool_max_lifetime);
        assert_eq!(max_lifetime("postgres://localhost").unwrap(), None);
        assert_eq!(
            max_lifetime("postgres://localhost?pool_max_lifetime=1800").unwrap(),
            Some(Duration::from_secs(1800))
        );
        assert_eq!(
            max_lifetime("postgres://localhost?pool_max_lifetime=0").unwrap(),
            None
        );
        assert!(matches!(
            max_lifetime("postgres://localhost?pool_max_lifetime=-1"),
            Err(Error::InvalidOpts(_))
        ));
    }

    #[test]
    fn tls_mode_defaults_to_insecure() {
        assert_eq!(TlsMode::default(), TlsMode::Insecure);
        assert_eq!(Opts::default().tls_mode, TlsMode::Insecure);
        assert_eq!(
            Opts::try_from("postgres://alice@localhost/db")
                .unwrap()
                .tls_mode,
            TlsMode::Insecure
        );
    }

    #[test]
    fn parses_tls_mode_from_url() {
        for (value, expected) in [
            ("insecure", TlsMode::Insecure),
            ("pki", TlsMode::Pki),
            ("channel-binding", TlsMode::ChannelBinding),
            ("channelbinding", TlsMode::ChannelBinding),
            ("hardened", TlsMode::Hardened),
            ("Insecure", TlsMode::Insecure),
            ("PKI", TlsMode::Pki),
            ("Channel-Binding", TlsMode::ChannelBinding),
            ("ChannelBinding", TlsMode::ChannelBinding),
            ("CHANNELBINDING", TlsMode::ChannelBinding),
            ("HARDENED", TlsMode::Hardened),
        ] {
            let opts =
                Opts::try_from(format!("postgres://alice@localhost/db?tls_mode={value}").as_str())
                    .unwrap();
            assert_eq!(opts.tls_mode, expected, "{value}");
        }
    }

    #[test]
    fn last_tls_mode_parameter_wins() {
        let opts =
            Opts::try_from("postgres://alice@localhost/db?tls_mode=hardened&tls_mode=insecure")
                .unwrap();
        assert_eq!(opts.tls_mode, TlsMode::Insecure);
    }

    #[test]
    fn rejects_invalid_tls_mode() {
        for value in [
            "",
            "secure_pki",
            "secure_channel_binding",
            "channel_binding",
            "channel binding",
            "channel--binding",
            "require",
            "prefer",
            "disable",
            "hardened%20",
            "%00",
        ] {
            let err =
                Opts::try_from(format!("postgres://alice@localhost/db?tls_mode={value}").as_str())
                    .unwrap_err();
            assert!(
                matches!(&err, Error::InvalidOpts(message) if message.contains("Invalid tls_mode")),
                "{value}: {err}"
            );
        }
    }

    const URL_OPTIONS: [(&str, &str); 17] = [
        ("socket", "/run/.s.PGSQL.5432"),
        ("user", "bob"),
        ("password", "secret"),
        ("tls_mode", "pki"),
        ("application_name", "app"),
        ("pool_max_idle_conn", "1"),
        ("pool_max_concurrency", "1"),
        ("pool_max_lifetime", "1"),
        ("client_timeout.async_startup", "1"),
        ("client_timeout.async_query", "1"),
        ("client_timeout.tcp_connect_ms", "1"),
        ("client_timeout.socket_read_ms", "1"),
        ("client_timeout.socket_write_ms", "1"),
        ("client_timeout.pool_get", "1"),
        ("client_timeout.tcp_keepalive_idle_secs", "1"),
        ("client_timeout.tcp_keepalive_interval_secs", "1"),
        ("client_timeout.tcp_keepalive_count", "1"),
    ];

    #[test]
    fn url_option_names_match_exactly() {
        let parse = |name: &str, value: &str| {
            Opts::try_from(format!("postgres://alice@localhost/db?{name}={value}").as_str())
        };
        let assert_unknown = |name: &str, value: &str| {
            let result = parse(name, value);
            assert!(
                matches!(&result, Err(Error::InvalidOpts(message)) if message.contains(&format!("`{name}`"))),
                "{name}: {result:?}"
            );
        };

        for (name, value) in URL_OPTIONS {
            assert!(parse(name, value).unwrap().server_params.is_empty());
            let (last, without_last) = name.as_bytes().split_last().unwrap();
            assert!(last.is_ascii());
            assert_unknown(std::str::from_utf8(without_last).unwrap(), value);
            assert_unknown(&format!("{name}x"), value);
            assert_unknown(&format!("x{name}"), value);
            assert_unknown(&format!("x.{name}"), value);
            assert_unknown(&name.to_ascii_uppercase(), value);
        }
        for name in [
            "",
            "client_timeout",
            "client_timeout.",
            "client_timeout.query",
            "client_timeout.connect",
            "sslmode",
            "channel_binding",
            "search_path",
            "myapp.tenant",
            "server_params",
            "server_param.search_path",
            "SERVER_PARAMS.search_path",
        ] {
            assert_unknown(name, "1");
        }
        parse("server_params.search_path=public&search_path", "public").unwrap_err();
    }

    #[test]
    fn server_params_prefix_is_removed_and_the_rest_is_kept() {
        let opts = Opts::try_from(
            "postgres://alice@localhost/db?server_params.search_path=my%20schema&application_name=app&server_params.empty=&server_params.no_value&server_params%2Emyapp.tenant=a%3Db&server_params.search_path=public&server_params.client_timeout.async_query=60&server_params.server_params.x=1",
        )
        .unwrap();
        let server_params: Vec<_> = opts
            .server_params
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        assert_eq!(
            server_params,
            [
                ("search_path", "my schema"),
                ("empty", ""),
                ("no_value", ""),
                ("myapp.tenant", "a=b"),
                ("search_path", "public"),
                ("client_timeout.async_query", "60"),
                ("server_params.x", "1"),
            ]
        );
        assert_eq!(opts.application_name.as_deref(), Some("app"));
        assert_eq!(opts.client_timeout, ClientTimeout::default());
    }

    #[test]
    fn parses_application_name_from_url() {
        let opts = Opts::try_from("postgres://alice@localhost/db?application_name=app").unwrap();
        assert_eq!(opts.application_name.as_deref(), Some("app"));
    }

    #[test]
    fn tls_mode_requires_tls() {
        assert!(!TlsMode::Insecure.requires_tls());
        assert!(TlsMode::Pki.requires_tls());
        assert!(TlsMode::ChannelBinding.requires_tls());
        assert!(TlsMode::Hardened.requires_tls());
    }

    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    #[test]
    fn tls_mode_requires_certificate_verification() {
        assert!(!TlsMode::Insecure.requires_certificate_verification());
        assert!(TlsMode::Pki.requires_certificate_verification());
        assert!(!TlsMode::ChannelBinding.requires_certificate_verification());
        assert!(TlsMode::Hardened.requires_certificate_verification());
    }

    #[test]
    fn tls_mode_requires_channel_binding() {
        assert!(!TlsMode::Insecure.requires_channel_binding());
        assert!(!TlsMode::Pki.requires_channel_binding());
        assert!(TlsMode::ChannelBinding.requires_channel_binding());
        assert!(TlsMode::Hardened.requires_channel_binding());
    }
}
