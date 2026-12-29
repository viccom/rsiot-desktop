//! 网络小工具（P2-T2.3）：严格回环判定（从旧 `first_run` 迁出，不依赖 `loopback_http`）。

fn parse_http_authority(base: &str) -> Option<(&str, Option<&str>)> {
    let rest = base.trim().strip_prefix("http://")?;
    let authority = rest.split(['/', '?']).next()?;
    if authority.is_empty() {
        return None;
    }
    if let Some(bracketed) = authority.strip_prefix('[') {
        let (host, tail) = bracketed.split_once(']')?;
        return Some((host, tail.strip_prefix(':')));
    }
    match authority.rsplit_once(':') {
        Some((host, port)) => Some((host, Some(port))),
        None => Some((authority, None)),
    }
}

/// 基址是否指向本机回环（严格判定：主机名只认精确 `localhost`，其余须解析成 `IpAddr`
/// 且 `is_loopback()`；端口若给出必须是合法 u16；只支持 `http://`）。
pub fn is_loopback_base(base: &str) -> bool {
    let Some((host, port)) = parse_http_authority(base) else {
        return false;
    };
    if let Some(port) = port {
        if port.parse::<u16>().is_err() {
            return false;
        }
    }
    if host.is_empty() {
        return false;
    }
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}
