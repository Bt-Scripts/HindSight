use std::ffi::c_void;

use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle,
    WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData,
    WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts, WinHttpWriteData,
};
use windows::core::{HSTRING, PCWSTR, w};

use super::endpoint::Endpoint;
use super::upload::{Reply, Transport};

const RESOLVE_MS: i32 = 30_000;
const CONNECT_MS: i32 = 30_000;
const SEND_MS: i32 = 300_000;
const RECEIVE_MS: i32 = 300_000;
const WRITE_BYTES: usize = 64 * 1024;
const MAX_REPLY_BYTES: usize = 64 * 1024;
const READ_BYTES: usize = 256 * 1024;
const LENGTH_CHARS: usize = 32;
const TOO_BIG: &str = "The server sent back far more than this clip should be.";

pub type OnBytes<'a> = dyn FnMut(&[u8], u64, Option<u64>) -> Result<(), String> + 'a;

struct Handle(*mut c_void);

impl Handle {
    fn open(raw: *mut c_void, what: &str) -> Result<Self, String> {
        if raw.is_null() {
            Err(describe(what, &windows::core::Error::from_thread()))
        } else {
            Ok(Self(raw))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

pub struct WinHttp {
    connection: Handle,
    _session: Handle,
    secure: bool,
    path: HSTRING,
}

impl WinHttp {
    pub fn new(endpoint: &Endpoint) -> Result<Self, String> {
        let agent = HSTRING::from(format!("Hindsight/{}", env!("CARGO_PKG_VERSION")));
        let raw = unsafe { WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0) };
        let session = Handle::open(raw, "Starting the web client failed")?;
        unsafe { WinHttpSetTimeouts(session.0, RESOLVE_MS, CONNECT_MS, SEND_MS, RECEIVE_MS) }
            .map_err(|e| describe("Setting web timeouts failed", &e))?;
        let never = WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes();
        unsafe { WinHttpSetOption(Some(session.0.cast_const()), WINHTTP_OPTION_REDIRECT_POLICY, Some(&never)) }
            .map_err(|e| describe("Turning off web redirects failed", &e))?;
        let host = HSTRING::from(endpoint.host.as_str());
        let raw = unsafe { WinHttpConnect(session.0, &host, endpoint.port, 0) };
        let connection = Handle::open(raw, "Connecting to share.server failed")?;
        Ok(Self { connection, _session: session, secure: endpoint.secure, path: HSTRING::from(endpoint.path.as_str()) })
    }

    fn open_request(&self, verb: PCWSTR) -> Result<Handle, String> {
        let flags = if self.secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let raw = unsafe {
            WinHttpOpenRequest(self.connection.0, verb, &self.path, PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags)
        };
        Handle::open(raw, "Opening the web request failed")
    }

    pub fn get(&self, limit: u64, on_bytes: &mut OnBytes) -> Result<(), String> {
        let request = self.open_request(w!("GET"))?;
        unsafe { WinHttpSendRequest(request.0, None, None, 0, 0, 0) }
            .and_then(|()| unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) })
            .map_err(|e| describe("The server did not answer", &e))?;
        match status_code(&request)? {
            200 => {}
            404 | 410 => return Err("This clip is no longer on the server.".to_string()),
            status => return Err(format!("The server answered {status}.")),
        }
        let total = content_length(&request);
        if total.is_some_and(|total| total > limit) {
            return Err(TOO_BIG.to_string());
        }
        let mut buffer = vec![0u8; READ_BYTES];
        let mut received = 0u64;
        loop {
            let mut read = 0u32;
            unsafe { WinHttpReadData(request.0, buffer.as_mut_ptr().cast(), READ_BYTES as u32, &mut read) }
                .map_err(|e| describe("The download stopped", &e))?;
            if read == 0 {
                break;
            }
            received += u64::from(read);
            if received > limit {
                return Err(TOO_BIG.to_string());
            }
            on_bytes(&buffer[..read as usize], received, total)?;
        }
        match total {
            Some(total) if total != received => Err("The download stopped before the end. Try again.".to_string()),
            _ => Ok(()),
        }
    }
}

impl Transport for WinHttp {
    fn post(&self, headers: &[(&str, String)], body: &[u8], sent: &mut dyn FnMut(usize)) -> Result<Reply, String> {
        let text = header_block(headers)?;
        let wide: Vec<u16> = text.encode_utf16().collect();
        let len = u32::try_from(body.len()).map_err(|_| "That piece of the clip is too big.".to_string())?;
        let request = self.open_request(w!("POST"))?;
        unsafe { WinHttpSendRequest(request.0, Some(&wide), None, 0, len, 0) }
            .map_err(|e| describe("Sending the clip failed", &e))?;
        write_body(&request, body, sent)?;
        unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) }
            .map_err(|e| describe("The server did not answer", &e))?;
        let status = status_code(&request)?;
        let body = read_body(&request)?;
        Ok(Reply { status, body })
    }
}

fn write_body(request: &Handle, body: &[u8], sent: &mut dyn FnMut(usize)) -> Result<(), String> {
    let mut at = 0;
    while at < body.len() {
        let part = &body[at..body.len().min(at + WRITE_BYTES)];
        let mut written = 0u32;
        unsafe { WinHttpWriteData(request.0, Some(part.as_ptr().cast()), part.len() as u32, &mut written) }
            .map_err(|e| describe("Sending the clip failed", &e))?;
        if written == 0 {
            return Err("Sending the clip failed: the connection stopped taking data.".to_string());
        }
        at += written as usize;
        sent(at);
    }
    Ok(())
}

fn header_block(headers: &[(&str, String)]) -> Result<String, String> {
    let mut text = String::new();
    for (name, value) in headers {
        if value.contains(['\r', '\n']) || name.contains(['\r', '\n', ':']) {
            return Err(format!("The {name} header has a line break in it."));
        }
        text.push_str(&format!("{name}: {value}\r\n"));
    }
    Ok(text)
}

fn status_code(request: &Handle) -> Result<u16, String> {
    let mut status: u32 = 0;
    let mut size = size_of::<u32>() as u32;
    let mut index = 0u32;
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast()),
            &mut size,
            &mut index,
        )
    }
    .map_err(|e| describe("Reading the server's answer failed", &e))?;
    u16::try_from(status).map_err(|_| "The server answered with a bad status.".to_string())
}

fn content_length(request: &Handle) -> Option<u64> {
    let mut text = [0u16; LENGTH_CHARS];
    let mut size = size_of_val(&text) as u32;
    let mut index = 0u32;
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_CONTENT_LENGTH,
            PCWSTR::null(),
            Some(text.as_mut_ptr().cast()),
            &mut size,
            &mut index,
        )
    }
    .ok()?;
    let chars = (size as usize / size_of::<u16>()).min(LENGTH_CHARS);
    String::from_utf16_lossy(&text[..chars]).trim().parse().ok()
}

fn read_body(request: &Handle) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    loop {
        let mut available = 0u32;
        unsafe { WinHttpQueryDataAvailable(request.0, &mut available) }
            .map_err(|e| describe("Reading the server's answer failed", &e))?;
        if available == 0 || body.len() >= MAX_REPLY_BYTES {
            return Ok(body);
        }
        let want = (available as usize).min(MAX_REPLY_BYTES - body.len());
        let start = body.len();
        body.resize(start + want, 0);
        let mut read = 0u32;
        unsafe { WinHttpReadData(request.0, body[start..].as_mut_ptr().cast(), want as u32, &mut read) }
            .map_err(|e| describe("Reading the server's answer failed", &e))?;
        body.truncate(start + read as usize);
        if read == 0 {
            return Ok(body);
        }
    }
}

fn describe(what: &str, error: &windows::core::Error) -> String {
    let code = (error.code().0 as u32) & 0xFFFF;
    let reason = match code {
        12002 => "the server took too long to answer".to_string(),
        12007 => "the server name could not be found".to_string(),
        12029 | 12030 => "the connection to the server failed".to_string(),
        12038 | 12044 | 12045 | 12057 | 12175 => "the secure connection could not be set up".to_string(),
        _ => {
            let message = error.message();
            if message.trim().is_empty() { format!("error {code}") } else { message.trim().to_string() }
        }
    };
    format!("{what}: {reason}.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    const CREATED: &str = "HTTP/1.1 201 Created\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";

    fn answer_one_post(listener: &TcpListener, answer: &str) -> Vec<u8> {
        let (mut stream, _) = listener.accept().unwrap();
        let mut data = Vec::new();
        let mut buffer = [0u8; 32 * 1024];
        let body_at = loop {
            let read = stream.read(&mut buffer).unwrap();
            data.extend_from_slice(&buffer[..read]);
            if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                break at + 4;
            }
        };
        let head = String::from_utf8_lossy(&data[..body_at]).to_lowercase();
        let length: usize = head.split("content-length: ").nth(1).unwrap().lines().next().unwrap().parse().unwrap();
        while data.len() < body_at + length {
            let read = stream.read(&mut buffer).unwrap();
            data.extend_from_slice(&buffer[..read]);
        }
        stream.write_all(answer.as_bytes()).unwrap();
        data.split_off(body_at)
    }

    #[test]
    fn a_real_post_arrives_whole_and_reports_each_part_sent() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || answer_one_post(&listener, CREATED));
        let endpoint = Endpoint { secure: false, host: "127.0.0.1".into(), port, path: "/clips".into() };
        let body: Vec<u8> = (0..WRITE_BYTES * 3 + 7).map(|n| (n % 251) as u8).collect();
        let mut seen = Vec::new();
        let client = WinHttp::new(&endpoint).unwrap();
        let reply = client.post(&[("X-Clip-Name", "a.mp4".into())], &body, &mut |sent| seen.push(sent)).unwrap();
        assert_eq!(reply, Reply { status: 201, body: b"ok".to_vec() });
        assert!(server.join().unwrap() == body);
        assert_eq!(seen, [WRITE_BYTES, WRITE_BYTES * 2, WRITE_BYTES * 3, body.len()]);
    }

    #[test]
    fn a_redirect_is_returned_and_never_followed() {
        let elsewhere = TcpListener::bind("127.0.0.1:0").unwrap();
        elsewhere.set_nonblocking(true).unwrap();
        let target = elsewhere.local_addr().unwrap().port();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let answer = format!(
            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{target}/x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let server = std::thread::spawn(move || answer_one_post(&listener, &answer));
        let endpoint = Endpoint { secure: false, host: "127.0.0.1".into(), port, path: "/clips".into() };
        let client = std::thread::spawn(move || {
            WinHttp::new(&endpoint).unwrap().post(&[("Authorization", "Bearer k".into())], b"clip", &mut |_| {})
        });
        server.join().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut followed = false;
        while !client.is_finished() && !followed && std::time::Instant::now() < deadline {
            followed = elsewhere.accept().is_ok();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!followed && elsewhere.accept().is_err(), "the redirect was followed");
        assert_eq!(client.join().unwrap().unwrap().status, 302);
    }

    #[test]
    fn header_block_joins_lines_and_refuses_line_breaks() {
        let ok = header_block(&[("A", "1".into()), ("B", "two".into())]).unwrap();
        assert_eq!(ok, "A: 1\r\nB: two\r\n");
        assert!(header_block(&[("Authorization", "Bearer x\r\nEvil: 1".into())]).is_err());
        assert!(header_block(&[("Bad:Name", "x".into())]).is_err());
    }
}
