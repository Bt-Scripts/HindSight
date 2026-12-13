use tungstenite::handshake::server::{Callback, ErrorResponse, Request, Response};
use tungstenite::http::{StatusCode, header};

pub struct HandshakeGuard {
    port: u16,
}

impl HandshakeGuard {
    pub fn new(port: u16) -> Self {
        Self { port }
    }
}

impl Callback for HandshakeGuard {
    fn on_request(self, request: &Request, response: Response) -> Result<Response, ErrorResponse> {
        if request.headers().contains_key(header::ORIGIN) {
            return Err(forbidden());
        }
        let host = request
            .headers()
            .get(header::HOST)
            .and_then(|value| value.to_str().ok());
        match host {
            Some(host) if host_allowed(host, self.port) => Ok(response),
            _ => Err(forbidden()),
        }
    }
}

pub fn host_allowed(host: &str, port: u16) -> bool {
    let host = host.to_ascii_lowercase();
    host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}")
}

fn forbidden() -> ErrorResponse {
    let mut response = ErrorResponse::new(Some("forbidden".to_owned()));
    *response.status_mut() = StatusCode::FORBIDDEN;
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_loopback_hosts_with_port() {
        assert!(host_allowed("127.0.0.1:47811", 47811));
        assert!(host_allowed("localhost:47811", 47811));
        assert!(host_allowed("LocalHost:47811", 47811));
    }

    #[test]
    fn rejects_other_hosts_and_ports() {
        assert!(!host_allowed("127.0.0.1:47812", 47811));
        assert!(!host_allowed("evil.example:47811", 47811));
        assert!(!host_allowed("127.0.0.1", 47811));
        assert!(!host_allowed("localhost.evil.com:47811", 47811));
    }
}
