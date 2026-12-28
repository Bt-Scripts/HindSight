use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use std::io::ErrorKind;
use std::path::Path;

mod capture;

pub use capture::{Capture, CaptureSource, exe_stem};

pub const AAC_BITRATES_KBPS: [u32; 4] = [96, 128, 160, 192];
const TOKEN_BYTES: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Config {
    pub general: General,
    pub video: Video,
    pub audio: Audio,
    pub buffer: Buffer,
    pub hotkey: Hotkey,
    pub server: Server,
    pub capture: Capture,
    pub share: Share,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct General {
    pub clips_dir: String,
    pub start_with_windows: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum EncoderChoice {
    #[default]
    Auto,
    Nvenc,
    Hardware,
    Software,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Video {
    pub encoder: EncoderChoice,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub capture_cursor: bool,
}

impl Default for Video {
    fn default() -> Self {
        Self {
            encoder: EncoderChoice::Auto,
            width: 1920,
            height: 1080,
            fps: 60,
            bitrate_kbps: 15_000,
            capture_cursor: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Audio {
    pub desktop: bool,
    pub microphone: bool,
    pub bitrate_kbps: u32,
    pub push_to_talk: bool,
    pub push_to_talk_key: String,
}

impl Audio {
    pub fn push_to_talk_code(&self) -> Option<u32> {
        if !self.microphone || !self.push_to_talk {
            return None;
        }
        crate::ptt_key::code(&self.push_to_talk_key)
    }

    pub fn same_pipeline(&self, other: &Audio) -> bool {
        self.desktop == other.desktop && self.microphone == other.microphone && self.bitrate_kbps == other.bitrate_kbps
    }
}

impl Default for Audio {
    fn default() -> Self {
        Self {
            desktop: true,
            microphone: false,
            bitrate_kbps: 160,
            push_to_talk: false,
            push_to_talk_key: crate::ptt_key::DEFAULT_KEY.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Buffer {
    pub minutes: u32,
}

impl Default for Buffer {
    fn default() -> Self {
        Self { minutes: 15 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotkey {
    pub keys: String,
    pub seconds: u32,
}

impl Default for Hotkey {
    fn default() -> Self {
        Self {
            keys: "Ctrl+Shift+F9".to_string(),
            seconds: 120,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Server {
    pub enabled: bool,
    pub port: u16,
    pub token: String,
}

impl Default for Server {
    fn default() -> Self {
        Self {
            enabled: true,
            port: 47811,
            token: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Share {
    pub server: String,
    pub key: String,
}

impl Share {
    pub fn is_set(&self) -> bool {
        !self.server.trim().is_empty() && !self.key.trim().is_empty()
    }
}

#[derive(Debug)]
pub struct Loaded {
    pub config: Config,
    pub warnings: Vec<String>,
}

impl Config {
    pub fn parse(text: &str) -> Result<Self> {
        toml::from_str(text).map_err(|e| {
            let start = e.span().map_or(0, |span| span.start);
            let line = text.bytes().take(start).filter(|b| *b == b'\n').count() + 1;
            anyhow!("line {line}: {}", e.message())
        })
    }

    pub fn to_toml(&self) -> Result<String> {
        toml::to_string_pretty(self).context("serialising config")
    }

    pub fn sanitized(&self) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let mut w = |field: &str, value: u32, min: u32, max: u32| {
            let clamped = value.clamp(min, max);
            if clamped != value {
                warnings.push(format!("{field} = {value} is out of range, using {clamped}"));
            }
            clamped
        };
        let fps = w("video.fps", self.video.fps, 10, 240);
        let width = w("video.width", self.video.width, 320, 7680) & !1;
        let height = w("video.height", self.video.height, 240, 4320) & !1;
        let bitrate = w("video.bitrate_kbps", self.video.bitrate_kbps, 1_000, 150_000);
        let minutes = w("buffer.minutes", self.buffer.minutes, 1, 60);
        let hotkey_seconds = w("hotkey.seconds", self.hotkey.seconds, 5, minutes * 60);
        let audio_bitrate = nearest_aac_bitrate(self.audio.bitrate_kbps);
        if audio_bitrate != self.audio.bitrate_kbps {
            warnings.push(format!(
                "audio.bitrate_kbps = {} is not supported, using {audio_bitrate}",
                self.audio.bitrate_kbps
            ));
        }
        let push_to_talk_key = match crate::ptt_key::code(&self.audio.push_to_talk_key).and_then(crate::ptt_key::name) {
            Some(name) => name,
            None => {
                warnings.push(format!(
                    "audio.push_to_talk_key = {:?} is not a known key, using {}",
                    self.audio.push_to_talk_key,
                    crate::ptt_key::DEFAULT_KEY
                ));
                crate::ptt_key::DEFAULT_KEY.to_string()
            }
        };
        let port = if self.server.port < 1024 {
            warnings.push(format!("server.port = {} is reserved, using 47811", self.server.port));
            47811
        } else {
            self.server.port
        };
        let (capture, capture_warnings) = self.capture.sanitized_for(minutes);
        warnings.extend(capture_warnings);
        let share = Share {
            server: self.share.server.trim().trim_end_matches('/').to_string(),
            key: self.share.key.trim().to_string(),
        };
        let config = Self {
            video: Video {
                fps,
                width,
                height,
                bitrate_kbps: bitrate,
                ..self.video.clone()
            },
            audio: Audio {
                bitrate_kbps: audio_bitrate,
                push_to_talk_key,
                ..self.audio.clone()
            },
            buffer: Buffer { minutes },
            hotkey: Hotkey {
                seconds: hotkey_seconds,
                ..self.hotkey.clone()
            },
            server: Server {
                port,
                ..self.server.clone()
            },
            capture,
            share,
            ..self.clone()
        };
        (config, warnings)
    }

    fn with_token(&self, token: String) -> Self {
        Self {
            server: Server {
                token,
                ..self.server.clone()
            },
            ..self.clone()
        }
    }
}

fn nearest_aac_bitrate(kbps: u32) -> u32 {
    AAC_BITRATES_KBPS
        .iter()
        .copied()
        .min_by_key(|b| b.abs_diff(kbps))
        .unwrap_or(160)
}

pub fn new_token() -> Result<String> {
    let mut bytes = [0u8; TOKEN_BYTES];
    getrandom::fill(&mut bytes).map_err(|e| anyhow!("generating token: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn load_or_create(path: &Path) -> Result<Loaded> {
    let mut warnings = Vec::new();
    let existing = match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let config = match existing.as_deref().map(Config::parse) {
        None => {
            let created = Config::default().with_token(new_token()?);
            save(path, &created)?;
            created
        }
        Some(Ok(parsed)) if parsed.server.token.is_empty() => {
            let updated = parsed.with_token(new_token()?);
            save(path, &updated)?;
            updated
        }
        Some(Ok(parsed)) => parsed,
        Some(Err(e)) => {
            warnings.push(format!("config.toml has an error, defaults are in use: {e:#}"));
            Config::default().with_token(new_token()?)
        }
    };
    let (config, mut sanitize_warnings) = config.sanitized();
    warnings.append(&mut sanitize_warnings);
    Ok(Loaded { config, warnings })
}

#[cfg(test)]
pub fn update_file(path: &Path, change: impl FnOnce(&Config) -> Config) -> Result<Config> {
    let current = match std::fs::read_to_string(path) {
        Ok(text) => Config::parse(&text)?,
        Err(e) if e.kind() == ErrorKind::NotFound => Config::default(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let next = change(&current);
    save(path, &next)?;
    Ok(next)
}

pub fn save(path: &Path, config: &Config) -> Result<()> {
    let text = config.to_toml()?;
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_push_to_talk_keys_fall_back_to_the_default() {
        let mut config = Config::default();
        config.audio.push_to_talk_key = "Mouse1".into();
        let (fixed, warnings) = config.sanitized();
        assert_eq!(fixed.audio.push_to_talk_key, crate::ptt_key::DEFAULT_KEY);
        assert_eq!(warnings.len(), 1);
        config.audio.push_to_talk_key = "mouse4".into();
        assert_eq!(config.sanitized().0.audio.push_to_talk_key, "Mouse4");
    }

    #[test]
    fn old_config_files_load_with_push_to_talk_off() {
        let config = Config::parse("[audio]\nmicrophone = true\n").unwrap();
        assert!(!config.audio.push_to_talk);
        assert_eq!(config.audio.push_to_talk_key, crate::ptt_key::DEFAULT_KEY);
    }

    fn temp_file(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("hindsight-test-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir.join("config.toml")
    }

    #[test]
    fn share_settings_are_trimmed_and_only_set_with_both_parts() {
        let config = Config::parse("[share]\nserver = \" https://portal.example.test/ \"\nkey = \" abc \"\n").expect("parse");
        let (clean, warnings) = config.sanitized();
        assert!(warnings.is_empty());
        assert_eq!(clean.share.server, "https://portal.example.test");
        assert_eq!(clean.share.key, "abc");
        assert!(clean.share.is_set());
        assert!(!Share { server: "https://x".into(), key: " ".into() }.is_set());
        assert!(!Config::default().share.is_set());
    }

    #[test]
    fn default_round_trips_through_toml() {
        let text = Config::default().to_toml().expect("serialise");
        assert_eq!(Config::parse(&text).expect("parse"), Config::default());
    }

    #[test]
    fn partial_file_keeps_other_defaults() {
        let config = Config::parse("[video]\nfps = 30\n").expect("parse");
        assert_eq!(config.video.fps, 30);
        assert_eq!(config.video.width, 1920);
        assert_eq!(config.hotkey, Hotkey::default());
    }

    #[test]
    fn encoder_choice_uses_lowercase_names() {
        let config = Config::parse("[video]\nencoder = \"nvenc\"\n").expect("parse");
        assert_eq!(config.video.encoder, EncoderChoice::Nvenc);
        assert!(Config::parse("[video]\nencoder = \"magic\"\n").is_err());
    }

    #[test]
    fn sanitize_clamps_and_reports() {
        let mut config = Config::default();
        config.video.fps = 1000;
        config.video.width = 1281;
        config.audio.bitrate_kbps = 150;
        config.buffer.minutes = 2;
        config.hotkey.seconds = 600;
        config.server.port = 80;
        let (clean, warnings) = config.sanitized();
        assert_eq!(clean.video.fps, 240);
        assert_eq!(clean.video.width, 1280);
        assert_eq!(clean.audio.bitrate_kbps, 160);
        assert_eq!(clean.hotkey.seconds, 120);
        assert_eq!(clean.server.port, 47811);
        assert_eq!(clean.capture.autosave_seconds, 120);
        assert_eq!(warnings.len(), 5);
    }

    #[test]
    fn sanitize_leaves_defaults_untouched() {
        let (clean, warnings) = Config::default().sanitized();
        assert_eq!(clean, Config::default());
        assert!(warnings.is_empty());
    }

    #[test]
    fn token_is_64_hex_chars_and_random() {
        let a = new_token().expect("token");
        let b = new_token().expect("token");
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn missing_file_is_created_with_token() {
        let path = temp_file("create");
        let _ = std::fs::remove_file(&path);
        let loaded = load_or_create(&path).expect("load");
        assert_eq!(loaded.config.server.token.len(), 64);
        let reread = Config::parse(&std::fs::read_to_string(&path).expect("read")).expect("parse");
        assert_eq!(reread.server.token, loaded.config.server.token);
    }

    #[test]
    fn update_file_changes_one_field_and_keeps_others() {
        let path = temp_file("update");
        std::fs::write(&path, "[video]\nfps = 30\n").expect("write");
        let next = update_file(&path, |c| Config {
            general: General { start_with_windows: true, ..c.general.clone() },
            ..c.clone()
        })
        .expect("update");
        assert!(next.general.start_with_windows);
        let reread = Config::parse(&std::fs::read_to_string(&path).expect("read")).expect("parse");
        assert_eq!(reread.video.fps, 30);
        assert!(reread.general.start_with_windows);
    }

    #[test]
    fn a_broken_share_key_is_never_repeated_in_the_warning() {
        let path = temp_file("secret");
        std::fs::write(&path, "[share]\nserver = \"https://x\"\nkey = \"hunter2secret\n").expect("write");
        let loaded = load_or_create(&path).expect("load");
        assert_eq!(loaded.warnings.len(), 1);
        assert!(!loaded.warnings[0].contains("hunter2secret"), "{}", loaded.warnings[0]);
        assert!(loaded.warnings[0].contains("line 3"), "{}", loaded.warnings[0]);
    }

    #[test]
    fn broken_file_is_left_alone_and_warns() {
        let path = temp_file("broken");
        std::fs::write(&path, "[video\nfps = ").expect("write");
        let loaded = load_or_create(&path).expect("load");
        assert_eq!(loaded.warnings.len(), 1);
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "[video\nfps = ");
        assert_eq!(loaded.config.video, Video::default());
    }
}
