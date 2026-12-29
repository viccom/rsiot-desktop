//! 极简 HTTP/1.1 客户端（仅 loopback http 场景）：首启口令轮换（`first_run`）与演示工程
//! 播种（`provision`）共用。`Connection: close` 一次收完、解 chunked；不引入依赖
//!（core 只依赖 serde/toml/rand/sysinfo；reqwest 是 webapp-host 的事）。
//!
//! 只支持 `http://`（桌面只对回环核心说话）；https 基址直接报错，不静默降级。

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

use serde_json::Value;

/// 连接/读/写超时（回环核心：核心刚 ready 时首次请求可能慢一点）。
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const READ_TIMEOUT: Duration = Duration::from_secs(8);

/// 一次 JSON 请求：`body = None` 即无请求体（GET）。返回 `(status, body文本)`。
/// 连接失败/响应不可解析 → `Err`；HTTP 错误码原样返回由调用方判定。
pub fn request_json(
    base_url: &str,
    method: &str,
    path: &str,
    body: Option<&Value>,
    bearer: Option<&str>,
) -> Result<(u16, String), String> {
    let (host, port) = parse_http_base(base_url)?;
    let addr: SocketAddr = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|error| format!("解析 {host}:{port} 失败：{error}"))?
        .next()
        .ok_or_else(|| format!("解析 {host}:{port} 无地址"))?;
    let mut stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
        .map_err(|error| format!("连接 {host}:{port} 失败：{error}"))?;
    stream.set_write_timeout(Some(WRITE_TIMEOUT)).ok();
    stream.set_read_timeout(Some(READ_TIMEOUT)).ok();
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        payload.len()
    );
    if let Some(bearer) = bearer {
        request.push_str("Authorization: ");
        request.push_str(bearer);
        request.push_str("\r\n");
    }
    request.push_str("\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("发送请求失败：{error}"))?;
    if !payload.is_empty() {
        stream
            .write_all(payload.as_bytes())
            .map_err(|error| format!("发送请求体失败：{error}"))?;
    }
    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|error| format!("读取响应失败：{error}"))?;
    // 头/体切分与 chunk 解包都在**字节**上做，最后才 lossy 解码：在 `&str` 上按 chunk 长度
    // 切片，边界落在多字节 UTF-8 中间会直接 panic（画面 JSON 含中文；2026-12-29 审查）。
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or("响应缺少头部结束标记")?;
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let mut body: &[u8] = &raw[split + 4..];
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or("响应状态行无法解析")?;
    let decoded;
    if head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        decoded = decode_chunked(body);
        body = &decoded;
    }
    Ok((status, String::from_utf8_lossy(body).to_string()))
}

/// `http://host[:port][/path]` → (host, port)；拒绝 https（桌面只对 loopback 核心说话）。
pub fn parse_http_base(base: &str) -> Result<(String, u16), String> {
    let rest = base.trim().trim_end_matches('/');
    let rest = rest
        .strip_prefix("http://")
        .ok_or("只支持 http:// 核心基址")?;
    let authority = rest.split(['/', '?']).next().unwrap_or("");
    if authority.is_empty() {
        return Err("核心基址缺少主机".into());
    }
    if let Some(bracketed) = authority.strip_prefix('[') {
        let (host, tail) = bracketed.split_once(']').ok_or("IPv6 基址缺少 ]")?;
        let port = tail
            .strip_prefix(':')
            .map(|p| p.parse::<u16>())
            .transpose()
            .map_err(|_| "端口非法".to_string())?
            .unwrap_or(80);
        return Ok((host.to_string(), port));
    }
    match authority.rsplit_once(':') {
        Some((host, port)) => {
            let port = port
                .parse::<u16>()
                .map_err(|_| format!("端口非法：{port:?}"))?;
            Ok((host.to_string(), port))
        }
        None => Ok((authority.to_string(), 80)),
    }
}

/// 按 RFC 7230 解 chunked（在字节上切片；长度行按 lossy 文本解析，忽略扩展参数）。
fn decode_chunked(mut rest: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(pos) = find_crlf(rest) {
        let size_line = String::from_utf8_lossy(&rest[..pos]);
        let size = usize::from_str_radix(size_line.trim().split(';').next().unwrap_or("0"), 16)
            .unwrap_or(0);
        if size == 0 {
            break;
        }
        let tail = &rest[pos + 2..];
        if tail.len() < size {
            out.extend_from_slice(tail);
            break;
        }
        out.extend_from_slice(&tail[..size]);
        rest = tail[size..].strip_prefix(b"\r\n").unwrap_or(&tail[size..]);
    }
    out
}

fn find_crlf(haystack: &[u8]) -> Option<usize> {
    haystack.windows(2).position(|window| window == b"\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    #[test]
    fn http_base_parsing() {
        assert_eq!(
            parse_http_base("http://127.0.0.1:21000").unwrap(),
            ("127.0.0.1".into(), 21000)
        );
        assert_eq!(
            parse_http_base("http://127.0.0.1:21000/").unwrap(),
            ("127.0.0.1".into(), 21000)
        );
        assert_eq!(
            parse_http_base("http://host/api/v1").unwrap(),
            ("host".into(), 80)
        );
        assert_eq!(
            parse_http_base("http://[::1]:8789").unwrap(),
            ("::1".into(), 8789)
        );
        assert!(parse_http_base("https://example.test").is_err());
        assert!(parse_http_base("http://").is_err());
    }

    #[test]
    fn chunked_bodies_are_decoded() {
        let body = b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        assert_eq!(decode_chunked(body), b"hello world");
        // 带扩展参数的长度行
        assert_eq!(decode_chunked(b"2;x=1\r\nhi\r\n0\r\n\r\n"), b"hi");
    }

    /// 2026-12-29 审查：chunk 边界切在多字节 UTF-8 中间不得 panic（旧实现对 `&str` 按字节切片会炸）。
    #[test]
    fn chunk_boundary_inside_a_multibyte_char_does_not_panic() {
        // "你" = E4 BD A0，被切成 2 + 1 字节两块（规范 chunked：块边界落在字符中间）
        let body = b"2\r\n\xe4\xbd\r\n1\r\n\xa0\r\n0\r\n\r\n";
        let decoded = decode_chunked(body);
        assert_eq!(decoded, "你".as_bytes(), "字节原样拼接、不 panic");
        assert_eq!(String::from_utf8_lossy(&decoded), "你");
    }

    /// 真实 TCP 往返：GET 无体、PUT 带 JSON 体 + Bearer、chunked 响应解包。
    #[test]
    fn round_trips_get_and_put_against_a_tcp_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            // (请求行, 请求体) 按序；Authorization 头单独收（头字段名大小写不敏感）
            let mut requests = Vec::new();
            let mut auths = Vec::new();
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = String::new();
                reader.read_line(&mut head).unwrap();
                let mut content_length = 0usize;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    let lower = line.to_ascii_lowercase();
                    if let Some(value) = lower.strip_prefix("content-length:") {
                        content_length = value.trim().parse().unwrap();
                    }
                    if lower.starts_with("authorization:") {
                        auths.push(line.trim().to_string());
                    }
                }
                let mut body = vec![0u8; content_length];
                reader.read_exact(&mut body).unwrap();
                requests.push((
                    head.trim().to_string(),
                    String::from_utf8_lossy(&body).to_string(),
                ));
                let is_put = head.starts_with("PUT");
                let payload = if is_put {
                    "{\"status\":\"ok\"}"
                } else {
                    "{\"screens\":[\"a\"]}"
                };
                let response = if is_put {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                        payload.len()
                    )
                } else {
                    // chunked 编码：验证解包
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{payload}\r\n0\r\n\r\n",
                        payload.len()
                    )
                };
                stream.write_all(response.as_bytes()).unwrap();
            }
            (requests, auths)
        });
        let (status, body) = request_json(&base, "GET", "/api/v1/screens", None, None).unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, "{\"screens\":[\"a\"]}", "chunked 响应应被解包");
        let (status, body) = request_json(
            &base,
            "PUT",
            "/api/v1/screens/a",
            Some(&serde_json::json!({"name": "A"})),
            Some("Bearer t0k"),
        )
        .unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, "{\"status\":\"ok\"}");
        let (requests, auths) = server.join().unwrap();
        assert_eq!(
            requests[0],
            ("GET /api/v1/screens HTTP/1.1".into(), String::new()),
            "GET 不带请求体"
        );
        assert_eq!(requests[1].0, "PUT /api/v1/screens/a HTTP/1.1");
        assert_eq!(requests[1].1, "{\"name\":\"A\"}");
        assert_eq!(
            auths,
            vec!["Authorization: Bearer t0k".to_string()],
            "只有 PUT 带 Bearer"
        );
    }

    #[test]
    fn connection_refused_is_an_error_not_a_panic() {
        // 绑一个端口后立刻释放：几乎必然拒绝连接（仅验证错误路径不 panic）。
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        assert!(request_json(&base, "GET", "/", None, None).is_err());
    }
}
