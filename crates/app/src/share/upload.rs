use serde::Deserialize;
use std::io::Read;

pub const CHUNK_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
}

pub trait Transport {
    fn post(&self, headers: &[(&str, String)], body: &[u8], sent: &mut dyn FnMut(usize)) -> Result<Reply, String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uploaded {
    pub url: String,
    pub expires_at: u64,
    pub dm_error: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawReply {
    done: Option<bool>,
    token: Option<String>,
    url: Option<String>,
    expires_at: Option<String>,
    dm: Option<String>,
    dm_error: Option<String>,
    error: Option<String>,
}

enum Step {
    Next(String),
    Done(Uploaded),
}

const UNEXPECTED: &str = "The server sent back something unexpected.";

pub fn upload(
    transport: &dyn Transport,
    key: &str,
    name: &str,
    total: u64,
    reader: &mut dyn Read,
    progress: &mut dyn FnMut(u64),
) -> Result<Uploaded, String> {
    if total == 0 {
        return Err("The clip is empty.".to_string());
    }
    let encoded_name = percent_encode(name);
    let mut buffer = vec![0u8; CHUNK_BYTES.min(usize::try_from(total).unwrap_or(CHUNK_BYTES))];
    let mut start = 0u64;
    let mut token: Option<String> = None;
    loop {
        let len = usize::try_from((total - start).min(CHUNK_BYTES as u64)).unwrap_or(CHUNK_BYTES);
        let chunk = &mut buffer[..len];
        reader.read_exact(chunk).map_err(|e| format!("Reading the clip failed: {e}"))?;
        let end = start + len as u64 - 1;
        let mut headers = vec![
            ("Authorization", format!("Bearer {key}")),
            ("Content-Type", "application/octet-stream".to_string()),
            ("Content-Range", format!("bytes {start}-{end}/{total}")),
            ("X-Clip-Name", encoded_name.clone()),
        ];
        if let Some(token) = &token {
            headers.push(("X-Clip-Token", token.clone()));
        }
        let reply = transport.post(&headers, chunk, &mut |sent| progress(start + sent as u64))?;
        let last = end + 1 == total;
        match (parse_reply(&reply)?, last) {
            (Step::Next(next), false) => {
                token = Some(next);
                start = end + 1;
            }
            (Step::Done(uploaded), true) => return Ok(uploaded),
            _ => return Err(UNEXPECTED.to_string()),
        }
    }
}

fn parse_reply(reply: &Reply) -> Result<Step, String> {
    let raw: Option<RawReply> = serde_json::from_slice(&reply.body).ok();
    if reply.status == 401 {
        return Err("The upload key was refused. Check share.key in the settings file.".to_string());
    }
    if (300..400).contains(&reply.status) {
        return Err("share.server points to another address. Put its final address in the settings file.".to_string());
    }
    if reply.status == 404 {
        return Err("Clip uploads are not turned on at share.server.".to_string());
    }
    if reply.status >= 400 {
        let reason = raw.and_then(|r| r.error).unwrap_or_else(|| format!("The server answered {}.", reply.status));
        return Err(reason);
    }
    let raw = raw.ok_or_else(|| UNEXPECTED.to_string())?;
    match raw.done {
        Some(false) => raw.token.filter(|t| !t.is_empty()).map(Step::Next).ok_or_else(|| UNEXPECTED.to_string()),
        Some(true) => {
            let url = raw.url.filter(|u| u.starts_with("https://") || u.starts_with("http://"));
            let expires_at = raw.expires_at.as_deref().and_then(parse_iso);
            let (Some(url), Some(expires_at)) = (url, expires_at) else {
                return Err(UNEXPECTED.to_string());
            };
            let dm_error = match raw.dm.as_deref() {
                Some("sent") => None,
                _ => Some(raw.dm_error.unwrap_or_else(|| "The Discord DM was not sent.".to_string())),
            };
            Ok(Step::Done(Uploaded { url, expires_at, dm_error }))
        }
        None => Err(UNEXPECTED.to_string()),
    }
}

pub fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub fn parse_iso(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    if bytes.len() < 20 || bytes[4] != b'-' || bytes[7] != b'-' || bytes[10] != b'T' || bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }
    if !text.ends_with('Z') {
        return None;
    }
    let num = |range: std::ops::Range<usize>| text.get(range)?.parse::<u32>().ok();
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hour, minute, second) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let days = days_from_civil(i64::from(year), month, day);
    let secs = days * 86_400 + i64::from(hour * 3600 + minute * 60 + second);
    u64::try_from(secs).ok()
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = i64::from((month + 9) % 12);
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::io::Cursor;

    struct Fake {
        replies: RefCell<Vec<Reply>>,
        sent: RefCell<Vec<(Vec<(String, String)>, usize)>>,
    }

    impl Fake {
        fn new(replies: Vec<Reply>) -> Self {
            Self { replies: RefCell::new(replies.into_iter().rev().collect()), sent: RefCell::new(Vec::new()) }
        }

        fn header(&self, call: usize, name: &str) -> Option<String> {
            self.sent.borrow()[call].0.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone())
        }
    }

    impl Transport for Fake {
        fn post(&self, headers: &[(&str, String)], body: &[u8], sent: &mut dyn FnMut(usize)) -> Result<Reply, String> {
            sent(body.len() / 2);
            sent(body.len());
            let owned = headers.iter().map(|(n, v)| ((*n).to_string(), v.clone())).collect();
            self.sent.borrow_mut().push((owned, body.len()));
            self.replies.borrow_mut().pop().ok_or_else(|| "no more replies".to_string())
        }
    }

    fn json(status: u16, body: &str) -> Reply {
        Reply { status, body: body.as_bytes().to_vec() }
    }

    fn send(fake: &Fake, key: &str, name: &str, total: u64, reader: &mut dyn Read) -> Result<Uploaded, String> {
        upload(fake, key, name, total, reader, &mut |_| {})
    }

    const DONE: &str = r#"{"done":true,"url":"https://cdn.example.test/u/a.mp4","expiresAt":"2026-12-28T12:00:00.000Z","dm":"sent"}"#;

    #[test]
    fn small_clip_goes_in_one_piece() {
        let fake = Fake::new(vec![json(201, DONE)]);
        let data = vec![1u8; 10];
        let uploaded = send(&fake, "key", "My clip.mp4", 10, &mut Cursor::new(data)).expect("upload");
        assert_eq!(uploaded, Uploaded { url: "https://cdn.example.test/u/a.mp4".into(), expires_at: 1_798_459_200, dm_error: None });
        assert_eq!(fake.header(0, "Content-Range").as_deref(), Some("bytes 0-9/10"));
        assert_eq!(fake.header(0, "Authorization").as_deref(), Some("Bearer key"));
        assert_eq!(fake.header(0, "X-Clip-Name").as_deref(), Some("My%20clip.mp4"));
        assert_eq!(fake.header(0, "X-Clip-Token"), None);
    }

    #[test]
    fn big_clip_goes_in_pieces_carrying_each_token() {
        let total = CHUNK_BYTES as u64 * 2 + 5;
        let fake = Fake::new(vec![
            json(200, r#"{"done":false,"token":"t1"}"#),
            json(200, r#"{"done":false,"token":"t2"}"#),
            json(201, DONE),
        ]);
        let data = vec![0u8; usize::try_from(total).unwrap()];
        send(&fake, "key", "a.mp4", total, &mut Cursor::new(data)).expect("upload");
        let sent = fake.sent.borrow();
        assert_eq!(sent.iter().map(|(_, n)| *n).collect::<Vec<_>>(), [CHUNK_BYTES, CHUNK_BYTES, 5]);
        drop(sent);
        let chunk = CHUNK_BYTES as u64;
        assert_eq!(fake.header(1, "Content-Range"), Some(format!("bytes {chunk}-{}/{total}", 2 * chunk - 1)));
        assert_eq!(fake.header(1, "X-Clip-Token").as_deref(), Some("t1"));
        assert_eq!(fake.header(2, "X-Clip-Token").as_deref(), Some("t2"));
    }

    #[test]
    fn progress_counts_bytes_across_all_pieces() {
        let total = CHUNK_BYTES as u64 + 10;
        let fake = Fake::new(vec![json(200, r#"{"done":false,"token":"t1"}"#), json(201, DONE)]);
        let mut seen = Vec::new();
        let data = vec![0u8; CHUNK_BYTES + 10];
        upload(&fake, "key", "a.mp4", total, &mut Cursor::new(data), &mut |sent| seen.push(sent)).expect("upload");
        let piece = CHUNK_BYTES as u64;
        assert_eq!(seen, [piece / 2, piece, piece + 5, total]);
    }

    #[test]
    fn a_failed_dm_still_gives_the_link() {
        let body = r#"{"done":true,"url":"https://cdn.example.test/u/a.mp4","expiresAt":"2026-12-28T12:00:00Z","dm":"failed","dmError":"DMs are closed."}"#;
        let fake = Fake::new(vec![json(201, body)]);
        let uploaded = send(&fake, "key", "a.mp4", 3, &mut Cursor::new(vec![0u8; 3])).expect("upload");
        assert_eq!(uploaded.dm_error.as_deref(), Some("DMs are closed."));
    }

    #[test]
    fn server_errors_become_sentences() {
        let cases = [
            (json(401, r#"{"error":"nope"}"#), "upload key was refused"),
            (json(404, "<html>"), "not turned on"),
            (json(308, DONE), "points to another address"),
            (json(502, r#"{"error":"The CDN refused the clip: file size is too large"}"#), "file size is too large"),
            (json(500, "oops"), "answered 500"),
            (json(200, "not json"), "unexpected"),
            (json(200, r#"{"done":false}"#), "unexpected"),
            (json(201, r#"{"done":true,"url":"javascript:x","expiresAt":"2026-12-28T12:00:00Z","dm":"sent"}"#), "unexpected"),
        ];
        for (reply, expected) in cases {
            let fake = Fake::new(vec![reply]);
            let err = send(&fake, "key", "a.mp4", 3, &mut Cursor::new(vec![0u8; 3])).unwrap_err();
            assert!(err.contains(expected), "{err} should mention {expected}");
        }
    }

    #[test]
    fn a_reply_out_of_step_with_the_pieces_is_refused() {
        let fake = Fake::new(vec![json(201, DONE)]);
        let total = CHUNK_BYTES as u64 + 1;
        let err = send(&fake, "key", "a.mp4", total, &mut Cursor::new(vec![0u8; CHUNK_BYTES + 1])).unwrap_err();
        assert!(err.contains("unexpected"));
        let early = Fake::new(vec![json(200, r#"{"done":false,"token":"t"}"#)]);
        assert!(send(&early, "key", "a.mp4", 3, &mut Cursor::new(vec![0u8; 3])).is_err());
    }

    #[test]
    fn empty_or_short_files_fail_before_sending_anything() {
        let fake = Fake::new(vec![]);
        assert!(send(&fake, "key", "a.mp4", 0, &mut Cursor::new(Vec::new())).unwrap_err().contains("empty"));
        assert!(send(&fake, "key", "a.mp4", 10, &mut Cursor::new(vec![0u8; 4])).unwrap_err().contains("Reading"));
        assert!(fake.sent.borrow().is_empty());
    }

    #[test]
    fn percent_encoding_keeps_only_unreserved_characters() {
        assert_eq!(percent_encode("Hindsight 2026-12-14 (3m).mp4"), "Hindsight%202026-12-14%20%283m%29.mp4");
        assert_eq!(percent_encode("é\r\n"), "%C3%A9%0D%0A");
    }

    #[test]
    fn parses_utc_iso_times() {
        assert_eq!(parse_iso("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_iso("2026-12-28T12:00:00.000Z"), Some(1_798_459_200));
        assert_eq!(parse_iso("2000-02-29T23:59:59Z"), Some(951_868_799));
        for bad in ["", "2026-12-28", "2026-12-28T12:00:00+01:00", "2026-13-01T00:00:00Z", "abcd-ef-ghTij:kl:mnZ"] {
            assert_eq!(parse_iso(bad), None, "{bad}");
        }
    }
}
