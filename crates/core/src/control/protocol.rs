use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{MAX_CLIP_SECONDS, MIN_CLIP_SECONDS, PROTOCOL_VERSION};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Unauthorized,
    BadRequest,
    Busy,
    NotRecording,
    DiskFull,
    Internal,
    NotConfigured,
    NoClips,
    UploadFailed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientMessage {
    Hello {
        token: Option<String>,
    },
    SaveClip {
        token: Option<String>,
        id: String,
        seconds: u32,
    },
    Status {
        token: Option<String>,
    },
    UploadLatest {
        token: Option<String>,
        id: String,
    },
    Ping,
}

impl ClientMessage {
    pub fn token(&self) -> Option<&str> {
        match self {
            Self::Hello { token }
            | Self::Status { token }
            | Self::SaveClip { token, .. }
            | Self::UploadLatest { token, .. } => token.as_deref(),
            Self::Ping => None,
        }
    }

    pub fn requires_token(&self) -> bool {
        !matches!(self, Self::Ping)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub id: Option<String>,
    pub message: String,
}

#[derive(Debug, Deserialize)]
struct RawMessage {
    #[serde(rename = "type")]
    kind: String,
    token: Option<String>,
    id: Option<String>,
    seconds: Option<serde_json::Value>,
}

pub fn parse_client_message(text: &str) -> Result<ClientMessage, ParseError> {
    let raw: RawMessage = serde_json::from_str(text).map_err(|err| ParseError {
        id: None,
        message: format!("invalid message: {err}"),
    })?;
    let id = raw.id.clone();
    let fail = |message: &str| ParseError {
        id: id.clone(),
        message: message.to_owned(),
    };
    match raw.kind.as_str() {
        "hello" => Ok(ClientMessage::Hello { token: raw.token }),
        "status" => Ok(ClientMessage::Status { token: raw.token }),
        "ping" => Ok(ClientMessage::Ping),
        "upload_latest" => {
            let upload_id = raw
                .id
                .clone()
                .ok_or_else(|| fail("upload_latest requires id"))?;
            Ok(ClientMessage::UploadLatest {
                token: raw.token,
                id: upload_id,
            })
        }
        "save_clip" => {
            let clip_id = raw
                .id
                .clone()
                .ok_or_else(|| fail("save_clip requires id"))?;
            let seconds = parse_seconds(raw.seconds.as_ref())
                .ok_or_else(|| fail("seconds must be an unsigned integer"))?;
            Ok(ClientMessage::SaveClip {
                token: raw.token,
                id: clip_id,
                seconds,
            })
        }
        _ => Err(fail("unknown message type")),
    }
}

fn parse_seconds(value: Option<&serde_json::Value>) -> Option<u32> {
    value?.as_u64().and_then(|n| u32::try_from(n).ok())
}

pub fn validate_seconds(seconds: u32) -> bool {
    (MIN_CLIP_SECONDS..=MAX_CLIP_SECONDS).contains(&seconds)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    Hello {
        ok: bool,
        app: String,
        version: String,
        protocol: u32,
        buffer_seconds: u32,
    },
    SaveStarted {
        id: String,
    },
    SaveResult {
        id: String,
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        seconds: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        truncated: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<ErrorCode>,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    Status {
        ok: bool,
        recording: bool,
        paused: bool,
        buffer_seconds: u32,
    },
    UploadStarted {
        id: String,
    },
    UploadResult {
        id: String,
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        reused: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<ErrorCode>,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    Pong,
    Error {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        error: ErrorCode,
        message: String,
    },
}

impl ServerMessage {
    pub fn hello(app_version: &str, buffer_seconds: u32) -> Self {
        Self::Hello {
            ok: true,
            app: crate::APP_NAME.to_owned(),
            version: app_version.to_owned(),
            protocol: PROTOCOL_VERSION,
            buffer_seconds,
        }
    }

    pub fn save_success(id: &str, path: &Path, seconds: u32, truncated: bool) -> Self {
        Self::SaveResult {
            id: id.to_owned(),
            ok: true,
            path: Some(path.to_string_lossy().into_owned()),
            seconds: Some(seconds),
            truncated: Some(truncated),
            error: None,
            message: None,
        }
    }

    pub fn save_failure(id: &str, code: ErrorCode, message: String) -> Self {
        Self::SaveResult {
            id: id.to_owned(),
            ok: false,
            path: None,
            seconds: None,
            truncated: None,
            error: Some(code),
            message: Some(message),
        }
    }

    pub fn upload_success(id: &str, path: &Path, url: &str, reused: bool) -> Self {
        Self::UploadResult {
            id: id.to_owned(),
            ok: true,
            url: Some(url.to_owned()),
            path: Some(path.to_string_lossy().into_owned()),
            reused: Some(reused),
            error: None,
            message: None,
        }
    }

    pub fn upload_failure(id: &str, code: ErrorCode, message: String) -> Self {
        Self::UploadResult {
            id: id.to_owned(),
            ok: false,
            url: None,
            path: None,
            reused: None,
            error: Some(code),
            message: Some(message),
        }
    }

    pub fn error(id: Option<String>, code: ErrorCode, message: &str) -> Self {
        Self::Error {
            id,
            error: code,
            message: message.to_owned(),
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| {
            r#"{"type":"error","error":"internal","message":"serialisation failed"}"#.to_owned()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn to_value(message: &ServerMessage) -> Value {
        serde_json::from_str(&message.to_json()).expect("valid json")
    }

    #[test]
    fn parses_hello() {
        let parsed = parse_client_message(
            r#"{"type":"hello","token":"t","client":"streamdeck","version":"0.1.0"}"#,
        );
        assert_eq!(
            parsed,
            Ok(ClientMessage::Hello {
                token: Some("t".into())
            })
        );
    }

    #[test]
    fn parses_save_clip() {
        let parsed =
            parse_client_message(r#"{"type":"save_clip","id":"a1","seconds":30,"token":"t"}"#);
        assert_eq!(
            parsed,
            Ok(ClientMessage::SaveClip {
                token: Some("t".into()),
                id: "a1".into(),
                seconds: 30
            })
        );
    }

    #[test]
    fn parses_upload_latest() {
        let parsed = parse_client_message(r#"{"type":"upload_latest","id":"u1","token":"t"}"#);
        assert_eq!(
            parsed,
            Ok(ClientMessage::UploadLatest {
                token: Some("t".into()),
                id: "u1".into()
            })
        );
        let missing = parse_client_message(r#"{"type":"upload_latest","token":"t"}"#).unwrap_err();
        assert_eq!(missing.message, "upload_latest requires id");
        assert!(
            ClientMessage::UploadLatest {
                token: None,
                id: "x".into()
            }
            .requires_token()
        );
    }

    #[test]
    fn serialises_upload_results() {
        let ok = ServerMessage::upload_success("u", Path::new("C:\\x.mp4"), "https://cdn/u/x.mp4", true);
        assert_eq!(
            to_value(&ok),
            json!({"type":"upload_result","id":"u","ok":true,"url":"https://cdn/u/x.mp4","path":"C:\\x.mp4","reused":true})
        );
        let failed = ServerMessage::upload_failure("u", ErrorCode::NoClips, "none".into());
        assert_eq!(
            to_value(&failed),
            json!({"type":"upload_result","id":"u","ok":false,"error":"no_clips","message":"none"})
        );
        assert_eq!(
            to_value(&ServerMessage::UploadStarted { id: "u".into() }),
            json!({"type":"upload_started","id":"u"})
        );
    }

    #[test]
    fn upload_error_codes_use_snake_case() {
        let codes = [ErrorCode::NotConfigured, ErrorCode::NoClips, ErrorCode::UploadFailed];
        let names: Vec<Value> = codes.iter().map(|c| serde_json::to_value(c).expect("code")).collect();
        assert_eq!(names, [json!("not_configured"), json!("no_clips"), json!("upload_failed")]);
    }

    #[test]
    fn parses_ping_without_token() {
        assert_eq!(
            parse_client_message(r#"{"type":"ping"}"#),
            Ok(ClientMessage::Ping)
        );
        assert!(!ClientMessage::Ping.requires_token());
    }

    #[test]
    fn rejects_unknown_type_keeping_id() {
        let err = parse_client_message(r#"{"type":"nope","id":"x"}"#).unwrap_err();
        assert_eq!(err.id.as_deref(), Some("x"));
    }

    #[test]
    fn rejects_garbage_and_bad_seconds() {
        assert!(parse_client_message("not json").is_err());
        assert!(parse_client_message(r#"{"type":"save_clip","id":"a","seconds":-1}"#).is_err());
        assert!(parse_client_message(r#"{"type":"save_clip","id":"a","seconds":"9"}"#).is_err());
        assert!(parse_client_message(r#"{"type":"save_clip","seconds":9}"#).is_err());
    }

    #[test]
    fn seconds_range_is_enforced() {
        assert!(!validate_seconds(0));
        assert!(validate_seconds(1));
        assert!(validate_seconds(3600));
        assert!(!validate_seconds(3601));
    }

    #[test]
    fn serialises_hello() {
        let value = to_value(&ServerMessage::hello("1.2.3", 120));
        assert_eq!(
            value,
            json!({"type":"hello","ok":true,"app":"Hindsight","version":"1.2.3","protocol":1,"buffer_seconds":120})
        );
    }

    #[test]
    fn serialises_save_result_success() {
        let message = ServerMessage::save_success("a", Path::new("C:\\x.mp4"), 30, false);
        assert_eq!(
            to_value(&message),
            json!({"type":"save_result","id":"a","ok":true,"path":"C:\\x.mp4","seconds":30,"truncated":false})
        );
    }

    #[test]
    fn serialises_save_result_failure() {
        let message = ServerMessage::save_failure("a", ErrorCode::DiskFull, "full".into());
        assert_eq!(
            to_value(&message),
            json!({"type":"save_result","id":"a","ok":false,"error":"disk_full","message":"full"})
        );
    }

    #[test]
    fn serialises_error_without_id() {
        let message = ServerMessage::error(None, ErrorCode::NotRecording, "m");
        assert_eq!(
            to_value(&message),
            json!({"type":"error","error":"not_recording","message":"m"})
        );
    }

    #[test]
    fn serialises_status_and_pong() {
        let status = ServerMessage::Status {
            ok: true,
            recording: true,
            paused: false,
            buffer_seconds: 90,
        };
        assert_eq!(
            to_value(&status),
            json!({"type":"status","ok":true,"recording":true,"paused":false,"buffer_seconds":90})
        );
        assert_eq!(to_value(&ServerMessage::Pong), json!({"type":"pong"}));
    }
}
