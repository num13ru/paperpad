//! Command-line options for PaperSpoon.

use std::time::Duration;

use paper_protocol::v3;

use crate::live_now_playing::ProviderKind;
use crate::video::VideoSettings;

/// Default TCP port. Must match PaperPad's `COMPANION_PORT`.
pub(crate) const DEFAULT_PORT: u16 = paper_protocol::DEFAULT_TCP_PORT;
/// Default log file name for received activation lines.
pub(crate) const DEFAULT_LOG_FILE: &str = "paperspoon.log";
pub(crate) const DEFAULT_LATENCY_LOG_FILE: &str = "paperspoon.latency.jsonl";
/// Whether to forward actions to Hammerspoon via `open -g hammerspoon://`.
pub(crate) const FORWARD_TO_HAMMERSPOON: bool = true;

/// Parsed command line.
#[derive(Debug)]
pub(crate) struct Options {
    pub(crate) tasks: crate::session::tasks::Tasks,
    pub(crate) provider: DeckProvider,
    pub(crate) deck: std::sync::Arc<paperspoon::deck::Deck>,
    pub(crate) port: u16,
    pub(crate) log_path: String,
    pub(crate) latency_log_path: String,
    /// Also gates real Music commands, including activation.
    pub(crate) forward_url: bool,
    pub(crate) live_provider: ProviderKind,
    pub(crate) progress_interval: Duration,
    pub(crate) compression: HostCompression,
    pub(crate) video: VideoSettings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeckProvider {
    Url,
    Fake,
    Hammerspoon,
}
impl Options {
    pub(crate) fn media_enabled(&self) -> bool {
        self.provider != DeckProvider::Fake || self.live_provider == ProviderKind::Fake
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum HostCompression {
    Raw,
    #[default]
    Auto,
    Zstd,
}

impl HostCompression {
    pub(crate) fn negotiate(
        self,
        offered: Option<v3::Encodings>,
    ) -> Result<Option<v3::Encodings>, &'static str> {
        let supported = if self == Self::Raw {
            v3::Encodings::RAW
        } else {
            v3::Encodings::RAW_ZSTD
        };
        let agreed = offered.map(|offered| offered.intersection(supported));
        if self == Self::Zstd && !agreed.is_some_and(|agreed| agreed.supports(v3::Encoding::Zstd)) {
            return Err(
                "Zstandard is required. Enable PPFB v3 Zstandard on the client or select --compression=auto",
            );
        }
        Ok(agreed)
    }
}

pub(crate) fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut port = DEFAULT_PORT;
    let mut log_path = DEFAULT_LOG_FILE.to_string();
    let mut latency_log_path = DEFAULT_LATENCY_LOG_FILE.to_string();
    let mut forward_url = FORWARD_TO_HAMMERSPOON;
    let mut live_provider = ProviderKind::default();
    let mut progress_interval = Duration::from_secs(1);
    let mut compression = HostCompression::default();
    let mut video = VideoSettings::default();
    let mut deck = None;
    let mut provider = None;
    let mut catalog = None;
    let positional = args.iter().skip(1);
    for arg in positional {
        match arg.as_str() {
            value if value.starts_with("--task-catalog=") => {
                catalog = Some(std::path::Path::new(&value[15..]))
            }
            "--deck-provider=fake" => provider = Some(DeckProvider::Fake),
            "--deck-provider=hammerspoon" => provider = Some(DeckProvider::Hammerspoon),
            value if value.starts_with("--deck=") => deck = Some(std::path::Path::new(&value[7..])),
            "--no-forward-url" => {
                forward_url = false;
            }
            "--now-playing-fake" => live_provider = ProviderKind::Fake,
            value if value.starts_with("--video-") => video.set_option(value)?,
            value if value.starts_with("--") => parse_setting(
                value,
                &mut compression,
                &mut progress_interval,
                &mut latency_log_path,
            )?,
            _ => {
                // Positional: try port first, then log file.
                set_positional(arg, &mut port, &mut log_path);
            }
        }
    }
    let deck = paperspoon::deck::Deck::load(deck)?;
    let provider = provider.unwrap_or_else(|| {
        if deck.bundles().is_empty() && !deck.audio_enabled() {
            DeckProvider::Url
        } else {
            DeckProvider::Hammerspoon
        }
    });
    let deck = std::sync::Arc::new(deck);
    let tasks = crate::session::tasks::Tasks::new(
        deck.clone(),
        catalog,
        provider == DeckProvider::Fake,
        forward_url,
    )?;
    Ok(Options {
        tasks,
        provider,
        deck,
        port,
        log_path,
        latency_log_path,
        forward_url,
        live_provider,
        progress_interval,
        compression,
        video,
    })
}

fn parse_setting(
    value: &str,
    compression: &mut HostCompression,
    progress_interval: &mut Duration,
    latency_log_path: &mut String,
) -> Result<(), String> {
    match value.split_once('=') {
        Some(("--compression", mode)) => *compression = parse_compression(mode)?,
        Some(("--now-playing-progress-ms", ms)) => {
            *progress_interval = parse_progress_interval(ms)?
        }
        Some(("--latency-log", path)) => {
            if !path.is_empty() {
                path.clone_into(latency_log_path);
            }
        }
        _ => return Err(format!("unknown option {value}")),
    }
    Ok(())
}

fn set_positional(arg: &str, port: &mut u16, log_path: &mut String) {
    if *port == DEFAULT_PORT
        && let Ok(parsed) = arg.parse()
    {
        *port = parsed;
    } else if log_path == DEFAULT_LOG_FILE {
        arg.clone_into(log_path);
    }
}

fn parse_compression(value: &str) -> Result<HostCompression, String> {
    match value {
        "raw" => Ok(HostCompression::Raw),
        "auto" => Ok(HostCompression::Auto),
        "zstd" => Ok(HostCompression::Zstd),
        _ => Err("--compression requires raw, auto, or zstd".into()),
    }
}

fn parse_progress_interval(value: &str) -> Result<Duration, String> {
    value
        .parse::<u64>()
        .ok()
        .filter(|interval| matches!(interval, 100 | 250 | 500 | 1000 | 2000))
        .map(Duration::from_millis)
        .ok_or_else(|| "--now-playing-progress-ms expects 100, 250, 500, 1000, or 2000".into())
}
