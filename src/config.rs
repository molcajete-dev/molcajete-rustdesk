use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::Parser;
use serde::Deserialize;

use crate::telemetry::{LogFormat, TelemetryConfig};

const DEFAULT_LISTEN: &str = "0.0.0.0:4834";
const DEFAULT_LOG_LEVEL: &str = "info";
const DEFAULT_CONFIG_FILE: &str = "rustdesk.toml";

/// Command-line and environment configuration for `molcajete-rustdesk`.
///
/// Every option except `--config` is optional so `clap` preserves whether it
/// was supplied by flag/env versus left unset to fall back to `rustdesk.toml`
/// and then the built-in default (`flag > env > file > default`).
#[derive(Debug, Clone, Parser)]
#[command(name = "molcajete-rustdesk", version, about)]
pub struct CliArgs {
    /// Path to the TOML configuration file (defaults to `rustdesk.toml` if present).
    #[arg(short, long, env = "MOLCAJETE_RUSTDESK_CONFIG")]
    pub config: Option<PathBuf>,

    /// TCP bind address for HTTP, manifest, internal gateway API, WS, and client assets.
    #[arg(long, env = "MOLCAJETE_RUSTDESK_LISTEN")]
    pub listen: Option<SocketAddr>,

    /// Bearer shared secret expected from molcajete-gateway on /manifest.json and /internal/*.
    #[arg(long, env = "MOLCAJETE_RUSTDESK_SHARED_SECRET")]
    pub shared_secret: Option<String>,

    /// Path to file containing the trimmed shared secret.
    #[arg(long, env = "MOLCAJETE_RUSTDESK_SHARED_SECRET_FILE")]
    pub shared_secret_file: Option<PathBuf>,

    /// Optional default hbbs rendezvous server (host[:port], defaults to :21116).
    #[arg(long, env = "MOLCAJETE_RUSTDESK_DEFAULT_RENDEZVOUS_SERVER")]
    pub default_rendezvous_server: Option<String>,

    /// Optional default hbbr relay server (host[:port], defaults to :21117).
    #[arg(long, env = "MOLCAJETE_RUSTDESK_DEFAULT_RELAY_SERVER")]
    pub default_relay_server: Option<String>,

    /// Optional default Base64 Ed25519 public key (`id_ed25519.pub`) for hbbs/hbbr.
    #[arg(long, env = "MOLCAJETE_RUSTDESK_DEFAULT_SERVER_PUBLIC_KEY")]
    pub default_server_public_key: Option<String>,

    /// Tracing filter level (overridden by RUST_LOG when present).
    #[arg(long, env = "MOLCAJETE_RUSTDESK_LOG_LEVEL")]
    pub log_level: Option<String>,

    /// Log output format (text or json).
    #[arg(long, env = "MOLCAJETE_RUSTDESK_LOG_FORMAT", value_enum)]
    pub log_format: Option<LogFormat>,

    /// Address of the telemetry HTTP listener (/metrics, /healthz, /debug/pprof/*).
    #[arg(long, env = "MOLCAJETE_RUSTDESK_TELEMETRY_LISTEN")]
    pub telemetry_listen: Option<SocketAddr>,

    /// Serve CPU profiles on the telemetry listener (default: false).
    #[arg(
        long,
        env = "MOLCAJETE_RUSTDESK_PROFILING",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true"
    )]
    pub profiling: Option<bool>,
}

/// Settings loaded from `rustdesk.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileConfig {
    #[serde(default)]
    pub listen: Option<SocketAddr>,
    #[serde(default)]
    pub shared_secret: Option<String>,
    #[serde(default)]
    pub shared_secret_file: Option<PathBuf>,
    #[serde(default)]
    pub default_rendezvous_server: Option<String>,
    #[serde(default)]
    pub default_relay_server: Option<String>,
    #[serde(default)]
    pub default_server_public_key: Option<String>,
    #[serde(default)]
    pub log_level: Option<String>,
    #[serde(default)]
    pub log_format: Option<LogFormat>,
    #[serde(default)]
    pub telemetry_listen: Option<SocketAddr>,
    #[serde(default)]
    pub profiling: Option<bool>,
}

impl FileConfig {
    /// Reads and validates a `rustdesk.toml` file.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }

    /// Loads `explicit` if given (failing if missing), otherwise loads
    /// `default_path` if it exists.
    pub fn load_optional(
        explicit: Option<&Path>,
        default_path: &Path,
    ) -> anyhow::Result<(Self, Option<PathBuf>)> {
        if let Some(path) = explicit {
            return Ok((Self::load(path)?, Some(path.to_path_buf())));
        }
        if default_path.exists() {
            return Ok((Self::load(default_path)?, Some(default_path.to_path_buf())));
        }
        Ok((Self::default(), None))
    }
}

/// Server-wide optional RustDesk infrastructure defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerDefaults {
    pub rendezvous_server: Option<String>,
    pub relay_server: Option<String>,
    pub server_public_key: Option<String>,
}

/// Validated runtime configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub listen: SocketAddr,
    pub shared_secret: Option<String>,
    pub defaults: ServerDefaults,
    pub log_level: String,
    pub log_format: LogFormat,
    pub telemetry_listen: Option<SocketAddr>,
    pub profiling: bool,
}

impl Config {
    /// Resolves CLI/env arguments without loading a configuration file.
    pub fn from_args(args: CliArgs) -> anyhow::Result<Self> {
        Self::resolve(&args, &FileConfig::default())
    }

    /// Loads optional `rustdesk.toml` and resolves settings (`flag > env > file > default`).
    pub fn load(args: &CliArgs) -> anyhow::Result<(Self, Option<PathBuf>)> {
        let (file, loaded_from) =
            FileConfig::load_optional(args.config.as_deref(), Path::new(DEFAULT_CONFIG_FILE))?;
        let config = Self::resolve(args, &file)?;
        config.require_shared_secret()?;
        Ok((config, loaded_from))
    }

    /// The shared secret, which the server does not run without: anyone
    /// who reached it could otherwise start sessions and read decrypted
    /// connection parameters sent by `molcajete-gateway`.
    pub fn require_shared_secret(&self) -> anyhow::Result<&str> {
        match self.shared_secret.as_deref() {
            Some(secret) => Ok(secret),
            None => bail!(
                "a shared secret is required: set shared_secret_file or shared_secret in \
                 rustdesk.toml, or --shared-secret-file / --shared-secret \
                 (MOLCAJETE_RUSTDESK_SHARED_SECRET_FILE, MOLCAJETE_RUSTDESK_SHARED_SECRET), to the \
                 secret that molcajete-gateway has for this plugin"
            ),
        }
    }

    /// Resolves effective settings from parsed CLI/env options and a config file.
    pub fn resolve(args: &CliArgs, file: &FileConfig) -> anyhow::Result<Self> {
        if args.shared_secret.is_some() && args.shared_secret_file.is_some() {
            bail!("--shared-secret and --shared-secret-file are mutually exclusive");
        }
        if args.shared_secret.is_none()
            && args.shared_secret_file.is_none()
            && file.shared_secret.is_some()
            && file.shared_secret_file.is_some()
        {
            bail!("shared_secret and shared_secret_file are mutually exclusive");
        }

        let shared_secret = if let Some(s) = &args.shared_secret {
            Some(parse_inline_secret(s, "--shared-secret")?)
        } else if let Some(path) = &args.shared_secret_file {
            Some(read_secret_file(path)?)
        } else if let Some(s) = &file.shared_secret {
            Some(parse_inline_secret(s, "shared_secret")?)
        } else if let Some(path) = &file.shared_secret_file {
            Some(read_secret_file(path)?)
        } else {
            None
        };

        let listen = match args.listen.or(file.listen) {
            Some(addr) => addr,
            None => DEFAULT_LISTEN
                .parse()
                .context("parsing default listen address")?,
        };

        let log_level = args
            .log_level
            .as_deref()
            .or(file.log_level.as_deref())
            .unwrap_or(DEFAULT_LOG_LEVEL)
            .to_string();

        let defaults = ServerDefaults {
            rendezvous_server: trim_opt(
                args.default_rendezvous_server
                    .as_deref()
                    .or(file.default_rendezvous_server.as_deref()),
            ),
            relay_server: trim_opt(
                args.default_relay_server
                    .as_deref()
                    .or(file.default_relay_server.as_deref()),
            ),
            server_public_key: trim_opt(
                args.default_server_public_key
                    .as_deref()
                    .or(file.default_server_public_key.as_deref()),
            ),
        };

        Ok(Self {
            listen,
            shared_secret,
            defaults,
            log_level,
            log_format: args.log_format.or(file.log_format).unwrap_or_default(),
            telemetry_listen: args.telemetry_listen.or(file.telemetry_listen),
            profiling: args.profiling.or(file.profiling).unwrap_or(false),
        })
    }

    pub fn telemetry(&self) -> TelemetryConfig {
        TelemetryConfig {
            log_format: self.log_format,
            telemetry_listen: self.telemetry_listen,
            profiling: self.profiling,
        }
    }

    pub fn restart_required_changes(&self, next: &Self) -> Vec<&'static str> {
        let mut changed = Vec::new();
        if self.listen != next.listen {
            changed.push("listen");
        }
        if self.shared_secret != next.shared_secret {
            changed.push("shared_secret");
        }
        if self.defaults != next.defaults {
            changed.push("defaults");
        }
        if self.log_level != next.log_level {
            changed.push("log_level");
        }
        if self.log_format != next.log_format {
            changed.push("log_format");
        }
        if self.telemetry_listen != next.telemetry_listen {
            changed.push("telemetry_listen");
        }
        if self.telemetry_listen.is_none() && self.profiling != next.profiling {
            changed.push("profiling");
        }
        changed
    }
}

fn trim_opt(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn parse_inline_secret(raw: &str, label: &str) -> anyhow::Result<String> {
    let trimmed = raw.trim().to_string();
    if trimmed.is_empty() {
        bail!("{label} must not be empty");
    }
    Ok(trimmed)
}

fn read_secret_file(path: &Path) -> anyhow::Result<String> {
    let content = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    let trimmed = content.trim().to_string();
    if trimmed.is_empty() {
        bail!("shared secret file {} is empty", path.display());
    }
    Ok(trimmed)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_secret_is_required_to_run() -> anyhow::Result<()> {
        let bare = Config::from_args(CliArgs::try_parse_from(["molcajete-rustdesk"])?)?;
        let error = bare.require_shared_secret().unwrap_err().to_string();
        assert!(
            error.contains("MOLCAJETE_RUSTDESK_SHARED_SECRET_FILE"),
            "{error}"
        );

        let args = CliArgs::try_parse_from(["molcajete-rustdesk", "--shared-secret", " abc "])?;
        assert_eq!(Config::from_args(args)?.require_shared_secret()?, "abc");
        Ok(())
    }

    #[test]
    fn defaults_to_port_4834_without_secret() -> anyhow::Result<()> {
        let args = CliArgs::try_parse_from(["molcajete-rustdesk"])?;
        let cfg = Config::resolve(&args, &FileConfig::default())?;
        assert_eq!(cfg.listen, "0.0.0.0:4834".parse::<SocketAddr>()?);
        assert!(cfg.shared_secret.is_none());
        assert_eq!(cfg.log_level, "info");
        assert_eq!(cfg.log_format, LogFormat::Text);
        Ok(())
    }

    #[test]
    fn parses_example_config() -> anyhow::Result<()> {
        let file: FileConfig = toml::from_str(include_str!("../rustdesk.example.toml"))?;
        let empty = CliArgs::try_parse_from(["molcajete-rustdesk"])?;
        let cfg = Config::resolve(&empty, &file)?;
        assert_eq!(cfg.listen, "127.0.0.1:4834".parse::<SocketAddr>()?);
        assert!(!cfg.profiling);
        Ok(())
    }
}
