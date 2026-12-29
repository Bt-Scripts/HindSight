pub const CHUNK_PATH: &str = "/api/clips/chunk";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub secure: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
}

pub fn parse(server: &str) -> Result<Endpoint, String> {
    let base = parse_address(server)?;
    let path = format!("{}{CHUNK_PATH}", base.path.trim_end_matches('/'));
    Ok(Endpoint { path, ..base })
}

pub fn parse_link(url: &str) -> Result<Endpoint, String> {
    parse_address(url)
        .ok()
        .filter(|address| address.path.len() > 1)
        .ok_or_else(|| "The saved link for this clip is not a safe web address.".to_string())
}

fn parse_address(server: &str) -> Result<Endpoint, String> {
    let trimmed = server.trim();
    let (secure, rest) = if let Some(rest) = strip_prefix_ignore_case(trimmed, "https://") {
        (true, rest)
    } else if let Some(rest) = strip_prefix_ignore_case(trimmed, "http://") {
        (false, rest)
    } else {
        return Err(format!("share.server must start with https://, got {trimmed:?}"));
    };
    let (authority, base_path) = match rest.find('/') {
        Some(at) => rest.split_at(at),
        None => (rest, ""),
    };
    if authority.is_empty() || authority.contains(['@', ' ', '?', '#']) || base_path.contains(['?', '#']) {
        return Err(format!("share.server is not a web address: {trimmed:?}"));
    }
    let (host, port) = split_port(authority, if secure { 443 } else { 80 })?;
    if !secure && !is_loopback(&host) {
        return Err("share.server must use https:// so the key is never sent in the clear".to_string());
    }
    Ok(Endpoint { secure, host, port, path: base_path.to_string() })
}

fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then(|| &text[prefix.len()..])
}

fn split_port(authority: &str, default: u16) -> Result<(String, u16), String> {
    match authority.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() && !host.contains([':', '[', ']']) => {
            let port: u16 = port.parse().map_err(|_| format!("share.server has a bad port: {port:?}"))?;
            if port == 0 {
                return Err("share.server has a bad port: 0".to_string());
            }
            Ok((host.to_ascii_lowercase(), port))
        }
        Some(_) => Err(format!("share.server is not a web address: {authority:?}")),
        None if authority.contains(['[', ']']) => Err(format!("share.server is not a web address: {authority:?}")),
        None => Ok((authority.to_ascii_lowercase(), default)),
    }
}

fn is_loopback(host: &str) -> bool {
    host == "127.0.0.1"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_origin_gets_the_chunk_path() {
        assert_eq!(
            parse("https://Portal.Example.test").unwrap(),
            Endpoint { secure: true, host: "portal.example.test".into(), port: 443, path: "/api/clips/chunk".into() }
        );
        assert_eq!(parse(" https://portal.example.test/ ").unwrap().path, "/api/clips/chunk");
    }

    #[test]
    fn keeps_a_base_path_and_a_port() {
        let endpoint = parse("https://example.test:8443/portal/").unwrap();
        assert_eq!(endpoint.port, 8443);
        assert_eq!(endpoint.path, "/portal/api/clips/chunk");
    }

    #[test]
    fn plain_http_is_only_for_this_pc() {
        let local = parse("http://127.0.0.1:3000").unwrap();
        assert!(!local.secure);
        assert_eq!(local.port, 3000);
        assert!(parse("http://localhost").is_err());
        assert!(parse("http://portal.example.test").unwrap_err().contains("https://"));
    }

    #[test]
    fn a_clip_link_keeps_its_own_path_and_must_be_safe() {
        let link = parse_link("https://cdn.example.test/u/AbC.mp4").unwrap();
        assert_eq!((link.host.as_str(), link.path.as_str()), ("cdn.example.test", "/u/AbC.mp4"));
        for bad in ["https://cdn.example.test", "https://cdn.example.test/", "http://cdn.example.test/u/a.mp4", "file:///C:/a.mp4"] {
            assert!(parse_link(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn refuses_things_that_are_not_web_addresses() {
        for bad in ["", "portal.example.test", "ftp://x", "https://", "https://user@host", "https://host:x", "https://host:0", "https://host?x=1", "https://[::1]"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
