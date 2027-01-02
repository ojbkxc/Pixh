//! Only the Pixh extension protocol, over one IPv4 loopback connection.
//! No URL resolver, redirects, arbitrary HTTP methods, or retries.
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Payload {
    link: String,
    action: String,
    expected: Option<String>,
    text: Option<String>,
}

fn hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn endpoint(link: &str) -> Option<(u16, &str)> {
    let (port, key) = link.strip_prefix("http://127.0.0.1:")?.split_once("/#")?;
    let n = port.parse::<u16>().ok()?;
    (n >= 1024 && n.to_string() == port && hex(key)).then_some((n, key))
}

impl Payload {
    fn body(&self) -> Option<String> {
        let revision = self.expected.as_deref().is_some_and(hex);
        match self.action.as_str() {
            "read" if self.expected.is_none() && self.text.is_none() => {}
            "stop" if revision && self.text.is_none() => {}
            "send"
                if revision
                    && self.text.as_deref().is_some_and(|s| {
                        !s.trim().is_empty() && s.encode_utf16().count() <= 4000
                    }) => {}
            _ => return None,
        }
        Some(json!({"action":self.action,"expected":self.expected,"text":self.text}).to_string())
    }
}

fn response(stream: &mut BufReader<TcpStream>, timeout: u64, limit: usize) -> Option<Vec<u8>> {
    let deadline = Instant::now() + Duration::from_secs(timeout);
    let mut length = None;
    let mut remaining = 8192;
    let mut first = true;
    loop {
        stream
            .get_ref()
            .set_read_timeout(Some(deadline.checked_duration_since(Instant::now())?))
            .ok()?;
        let mut line = String::new();
        let n = stream.by_ref().take(remaining).read_line(&mut line).ok()?;
        remaining = remaining.checked_sub(n as u64)?;
        let line = line.strip_suffix("\r\n")?;
        if first {
            if line != "HTTP/1.1 200 OK" {
                return None;
            }
            first = false;
        } else if line.is_empty() {
            break;
        } else {
            let (name, value) = line.split_once(':')?;
            if name.eq_ignore_ascii_case("transfer-encoding") {
                return None;
            }
            if name.eq_ignore_ascii_case("content-length") {
                if length.is_some() {
                    return None;
                }
                length = Some(value.trim().parse::<usize>().ok()?);
            }
        }
    }
    let size = length.filter(|n| *n > 0 && *n <= limit)?;
    let mut data = vec![0; size];
    let mut offset = 0;
    while offset < size {
        stream
            .get_ref()
            .set_read_timeout(Some(deadline.checked_duration_since(Instant::now())?))
            .ok()?;
        let n = stream.read(&mut data[offset..]).ok()?;
        if n == 0 {
            return None;
        }
        offset += n;
    }
    Some(data)
}

pub(super) fn exchange(payload: Payload) -> Option<Value> {
    let (port, key) = endpoint(&payload.link)?;
    let body = payload.body()?;
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let socket = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).ok()?;
    socket
        .set_write_timeout(Some(Duration::from_secs(3)))
        .ok()?;
    let mut stream = BufReader::new(socket);
    // The server must know the public session prefix before receiving any
    // message or bearer credential. The remaining 192 bits stay secret.
    write!(
        stream.get_mut(),
        "GET /pixh/proof HTTP/1.1\r\nHost: {addr}\r\n\r\n"
    )
    .ok()?;
    if response(&mut stream, 3, 16)? != key.as_bytes()[..16] || !stream.buffer().is_empty() {
        return None;
    }
    write!(stream.get_mut(),"POST /session HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{addr}\r\nAuthorization: Bearer {key}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).ok()?;
    let raw = response(
        &mut stream,
        if payload.action == "read" { 5 } else { 120 },
        512 * 1024,
    )?;
    serde_json::from_slice(&raw).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_literal_pi_loopback_capabilities_are_accepted() {
        let key = "f".repeat(64);
        assert!(endpoint(&format!("http://127.0.0.1:5555/#{key}")).is_some());
        for address in [
            "localhost:5555",
            "127.0.0.1:80",
            "127.0.0.1:05555",
            "0.0.0.0:5555",
            "127.0.0.1:5555/path",
        ] {
            assert!(endpoint(&format!("http://{address}/#{key}")).is_none());
        }
        assert!(endpoint(&format!("http://127.0.0.1:5555/#{key}\r\n")).is_none());
        for action in ["send", "stop", "bash", "set_model"] {
            assert!(
                Payload {
                    link: String::new(),
                    action: action.into(),
                    text: None,
                    expected: None
                }
                .body()
                .is_none()
            );
        }
    }

    #[test]
    fn same_connection_proof_precedes_session_credentials() {
        for authorized in [false, true] {
            let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = std::thread::spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(4)))
                    .unwrap();
                let mut input = BufReader::new(stream);
                let mut header = String::new();
                while !header.ends_with("\r\n\r\n") {
                    assert!(input.read_line(&mut header).unwrap() > 0);
                }
                assert!(header.starts_with("GET /pixh/proof HTTP/1.1"));
                assert!(!header.contains("Bearer"));
                let proof = if authorized {
                    "aaaaaaaaaaaaaaaa"
                } else {
                    "bbbbbbbbbbbbbbbb"
                };
                write!(
                    input.get_mut(),
                    "HTTP/1.1 200 OK\r\nContent-Length: 16\r\n\r\n{proof}"
                )
                .unwrap();
                if !authorized {
                    assert_eq!(input.read(&mut [0]).unwrap(), 0);
                    return;
                }
                header.clear();
                while !header.ends_with("\r\n\r\n") {
                    assert!(input.read_line(&mut header).unwrap() > 0);
                }
                assert!(header.starts_with("POST /session HTTP/1.1"));
                assert!(header.contains(&format!("Bearer {}", "a".repeat(64))));
                let size = header
                    .lines()
                    .find_map(|line| line.strip_prefix("Content-Length: "))
                    .unwrap()
                    .parse::<usize>()
                    .unwrap();
                let mut body = vec![0; size];
                input.read_exact(&mut body).unwrap();
                assert_eq!(
                    serde_json::from_slice::<Value>(&body).unwrap()["action"],
                    "read"
                );
                input
                    .get_mut()
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")
                    .unwrap();
            });
            let result = exchange(Payload {
                link: format!("http://127.0.0.1:{port}/#{}", "a".repeat(64)),
                action: "read".into(),
                expected: None,
                text: None,
            });
            server.join().unwrap();
            assert_eq!(result, authorized.then(|| json!({})));
        }
    }
}
