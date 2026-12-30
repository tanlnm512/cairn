//! Shared minimal HTTP/1.1 client: request write, response framing, chunked decode.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

/// Upper bound on one HTTP response buffer (headers + body).
const MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;

/// One parsed HTTP/1.1 response.
pub struct HttpReply {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Perform one `Connection: close` HTTP/1.1 request over a fresh connection;
/// `extra_headers` are pre-rendered `Name: value` lines. Loopback-tool grade:
/// no TLS, no redirects, no keep-alive.
pub fn request(
    host: &str,
    port: u16,
    method: &str,
    path: &str,
    body: Option<&str>,
    extra_headers: &[&str],
    timeout: Duration,
) -> Result<HttpReply, String> {
    request_with_limit(
        host,
        port,
        method,
        path,
        body,
        extra_headers,
        timeout,
        MAX_RESPONSE_BYTES,
    )
}

#[allow(clippy::too_many_arguments)]
fn request_with_limit(
    host: &str,
    port: u16,
    method: &str,
    path: &str,
    body: Option<&str>,
    extra_headers: &[&str],
    timeout: Duration,
    max_bytes: usize,
) -> Result<HttpReply, String> {
    let deadline = Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| format!("invalid timeout {timeout:?}: out of range"))?;
    let bare = host.trim_matches(['[', ']']);
    let addrs: Vec<_> = (bare, port)
        .to_socket_addrs()
        .map_err(|e| format!("resolve {host}:{port}: {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("resolve {host}:{port}: no address"));
    }
    let mut stream = None;
    let mut last_connect_err = String::new();
    for addr in addrs {
        let Some(remaining) = remaining_time(deadline) else {
            return Err(format!("connect {host}:{port}: deadline exceeded"));
        };
        match TcpStream::connect_timeout(&addr, remaining) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(e) => last_connect_err = e.to_string(),
        }
    }
    let mut stream = stream.ok_or_else(|| format!("connect {host}:{port}: {last_connect_err}"))?;
    let host_header = if bare.contains(':') {
        format!("[{bare}]")
    } else {
        bare.to_string()
    };
    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: {host_header}:{port}\r\n");
    if let Some(body) = body {
        request.push_str("Content-Type: application/json\r\n");
        request.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    for header in extra_headers {
        request.push_str(header);
        request.push_str("\r\n");
    }
    request.push_str("Connection: close\r\n\r\n");
    let Some(write_left) = remaining_time(deadline) else {
        return Err("send: deadline exceeded".to_string());
    };
    stream
        .set_write_timeout(Some(write_left))
        .map_err(|e| e.to_string())?;
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("send: {e}"))?;
    if let Some(body) = body {
        let Some(write_left) = remaining_time(deadline) else {
            return Err("send: deadline exceeded".to_string());
        };
        stream
            .set_write_timeout(Some(write_left))
            .map_err(|e| e.to_string())?;
        stream
            .write_all(body.as_bytes())
            .map_err(|e| format!("send: {e}"))?;
    }
    let raw = read_bounded(&mut stream, deadline, max_bytes)?;
    parse_response(&raw)
}

fn remaining_time(deadline: Instant) -> Option<Duration> {
    let left = deadline.checked_duration_since(Instant::now())?;
    (!left.is_zero()).then_some(left)
}

fn read_bounded(
    stream: &mut TcpStream,
    deadline: Instant,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    let mut checked_headers = false;
    let mut complete_len = None;
    loop {
        let Some(remaining) = remaining_time(deadline) else {
            return Err("read: deadline exceeded".to_string());
        };
        // macOS refuses the option once the peer has reset the connection; a read then cannot block.
        if let Err(e) = stream.set_read_timeout(Some(remaining))
            && e.kind() != ErrorKind::InvalidInput
        {
            return Err(e.to_string());
        }
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if raw.len().saturating_add(n) > max_bytes {
                    return Err(format!("read: response exceeded {max_bytes} byte limit"));
                }
                raw.extend_from_slice(&buf[..n]);
                if !checked_headers && let Some(header_end) = find_subsequence(&raw, b"\r\n\r\n") {
                    checked_headers = true;
                    if let Some(len) = declared_content_length(&raw[..header_end]) {
                        let total = header_end.saturating_add(4).saturating_add(len);
                        if total > max_bytes {
                            return Err(format!(
                                "read: response Content-Length {len} exceeds {max_bytes} byte limit"
                            ));
                        }
                        complete_len = Some(total);
                    }
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e)
                if e.kind() == ErrorKind::ConnectionReset
                    && complete_len.is_some_and(|total| raw.len() >= total) =>
            {
                break;
            }
            Err(e) => return Err(format!("read: {e}")),
        }
    }
    Ok(raw)
}

fn declared_content_length(header_bytes: &[u8]) -> Option<usize> {
    let head = String::from_utf8_lossy(header_bytes);
    for line in head.split("\r\n").skip(1) {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.eq_ignore_ascii_case("content-length") {
            return value.trim().parse().ok();
        }
    }
    None
}

/// Decode one complete (read-to-end) response: status line, header walk, then
/// content-length, chunked, or eof-terminated body framing.
pub fn parse_response(raw: &[u8]) -> Result<HttpReply, String> {
    let header_end = find_subsequence(raw, b"\r\n\r\n")
        .ok_or_else(|| "response missing header terminator".to_string())?;
    let head = String::from_utf8_lossy(&raw[..header_end]);
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("bad status line: {status_line}"))?;
    let mut content_length: Option<usize> = None;
    let mut chunked = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            content_length = value.parse().ok();
        } else if name.eq_ignore_ascii_case("transfer-encoding")
            // contains(), so multi-coding headers ("gzip, chunked") still mean chunked
            && value.to_ascii_lowercase().contains("chunked")
        {
            chunked = true;
        }
    }
    let body_raw = &raw[header_end + 4..];
    let body = if chunked {
        decode_chunked(body_raw)?
    } else if let Some(len) = content_length {
        body_raw[..len.min(body_raw.len())].to_vec()
    } else {
        body_raw.to_vec()
    };
    Ok(HttpReply { status, body })
}

/// Concatenate chunked framing into the decoded body; chunk extensions after
/// `;` on a size line are ignored.
pub fn decode_chunked(body: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut rest = body;
    loop {
        let line_end = find_subsequence(rest, b"\r\n").ok_or("bad chunk size")?;
        let size_text = String::from_utf8_lossy(&rest[..line_end]);
        let size = usize::from_str_radix(size_text.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| "bad chunk size".to_string())?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            return Ok(out);
        }
        if rest.len() < size {
            return Err("truncated chunk".to_string());
        }
        out.extend_from_slice(&rest[..size]);
        rest = rest.get(size + 2..).unwrap_or(&[]);
    }
}

fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_content_length_chunked_and_eof_framings() {
        let raw =
            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 5\r\n\r\nhello";
        let reply = parse_response(raw).expect("parse");
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body, b"hello");

        let chunked =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n";
        let reply = parse_response(chunked).expect("parse chunked");
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body, b"hello");

        let eof = b"HTTP/1.1 200 OK\r\nX-Nothing: 1\r\n\r\neof-terminated";
        let reply = parse_response(eof).expect("parse eof");
        assert_eq!(reply.body, b"eof-terminated");
    }

    #[test]
    fn reports_bad_status_lines() {
        assert!(parse_response(b"garbage\r\n\r\n").is_err());
    }

    #[test]
    fn decodes_extension_suffixed_chunk_sizes() {
        let raw =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4;q=1\r\ncair\r\n0\r\n\r\n";
        let reply = parse_response(raw).expect("extension-suffixed chunk size");
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body, b"cair");
    }

    #[test]
    fn multi_coding_transfer_encoding_still_means_chunked() {
        let raw =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n";
        let reply = parse_response(raw).expect("multi-coding chunked");
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body, b"hello");
    }

    #[test]
    fn truncated_chunk_is_an_error() {
        assert!(decode_chunked(b"5\r\nhel").is_err());
    }

    #[test]
    fn ipv6_host_is_bracketed_in_host_header() {
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};
        use std::thread;

        let Ok(listener) = TcpListener::bind("[::1]:0") else {
            return;
        };
        let port = listener.local_addr().expect("addr").port();
        let captured = Arc::new(Mutex::new(String::new()));
        let log = Arc::clone(&captured);
        let server = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                if let Ok(n) = stream.read(&mut buf) {
                    *log.lock().expect("log") = String::from_utf8_lossy(&buf[..n]).into_owned();
                }
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
            }
        });
        let reply = request("::1", port, "GET", "/", None, &[], Duration::from_secs(2))
            .expect("ipv6 request");
        server.join().expect("server");
        assert_eq!(reply.status, 200);
        let req = captured.lock().expect("log");
        assert!(
            req.contains(&format!("Host: [::1]:{port}\r\n")),
            "unbracketed IPv6 Host header: {req}"
        );
    }

    #[test]
    fn slow_drip_response_hits_overall_deadline() {
        use std::net::TcpListener;
        use std::thread;
        use std::time::Instant;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 512];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n");
                for _ in 0..12 {
                    thread::sleep(Duration::from_millis(50));
                    if stream.write_all(b"x").is_err() {
                        break;
                    }
                }
            }
        });
        let started = Instant::now();
        let res = request(
            "127.0.0.1",
            port,
            "GET",
            "/",
            None,
            &[],
            Duration::from_millis(160),
        );
        let elapsed = started.elapsed();
        let _ = server.join();
        assert!(
            res.is_err(),
            "expected deadline error, got Ok in {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_millis(500),
            "exceeded overall deadline: {elapsed:?}"
        );
    }

    /// Windows may discard received bytes on a reset, so only Unix can promise the answer.
    #[cfg(unix)]
    #[test]
    fn a_complete_answer_survives_a_connection_reset() {
        use std::net::TcpListener;
        use std::thread;

        for (declared_len, complete) in [(2, true), (3, false)] {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
            let port = listener.local_addr().expect("addr").port();
            let server = thread::spawn(move || {
                let (mut stream, _) = listener.accept().expect("accept");
                // Closing with unread request bytes makes the kernel send a reset.
                stream.read_exact(&mut [0u8; 1]).expect("read one byte");
                let reply = format!(
                    "HTTP/1.1 401 Unauthorized\r\nContent-Length: {declared_len}\r\n\r\nno"
                );
                stream.write_all(reply.as_bytes()).expect("reply");
            });
            let reply = request(
                "127.0.0.1",
                port,
                "GET",
                "/",
                None,
                &[],
                Duration::from_secs(2),
            );
            server.join().expect("server");
            if complete {
                let reply = reply.expect("the answer was sent before the reset");
                assert_eq!((reply.status, reply.body.as_slice()), (401, &b"no"[..]));
            } else {
                assert!(reply.is_err(), "a cut-off answer must stay an error");
            }
        }
    }

    #[test]
    fn oversized_content_length_is_rejected() {
        use std::net::TcpListener;
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 512];
                let _ = stream.read(&mut buf);
                let _ =
                    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 200000000\r\n\r\nshort");
            }
        });
        let err = match request(
            "127.0.0.1",
            port,
            "GET",
            "/",
            None,
            &[],
            Duration::from_secs(2),
        ) {
            Ok(reply) => panic!("oversized response must fail, got status {}", reply.status),
            Err(err) => err,
        };
        let _ = server.join();
        assert!(err.contains("limit") || err.contains("large"), "{err}");
    }

    #[test]
    fn an_absurd_timeout_errors_instead_of_panicking() {
        let err = match request(
            "127.0.0.1",
            1,
            "GET",
            "/",
            None,
            &[],
            Duration::from_secs(u64::MAX),
        ) {
            Ok(_) => panic!("an out-of-range timeout must be rejected"),
            Err(err) => err,
        };
        assert!(err.contains("out of range"), "{err}");
    }

    #[test]
    fn streaming_body_past_limit_is_rejected() {
        use std::net::TcpListener;
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 512];
                let _ = stream.read(&mut buf);
                let body = "a".repeat(256);
                let reply = format!("HTTP/1.1 200 OK\r\n\r\n{body}");
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        let err = match request_with_limit(
            "127.0.0.1",
            port,
            "GET",
            "/",
            None,
            &[],
            Duration::from_secs(2),
            128,
        ) {
            Ok(reply) => panic!("expected size error, got status {}", reply.status),
            Err(err) => err,
        };
        let _ = server.join();
        assert!(err.contains("128 byte limit"), "{err}");
    }
}
