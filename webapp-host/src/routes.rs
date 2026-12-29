//! 声明式路由表（P1）：把 `[host.upstreams]` / `[[host.static]]` / `[[host.proxy]]`
//! 的 TOML 配置解析为可查询的匹配表。旧字段（`rsiot_base` / `simulator_base` / `mounts`）
//! 已在 `rsiot_desktop_core::load_config` 里翻译成同样的 v2 结构，这里只认 v2。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rsiot_desktop_core::{effective_upstreams, LauncherConfig, ProxyMatch};

use crate::strip_prefix_boundary;

/// 一次路由查询的结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteDecision {
    /// 反代到上游：`base` 已去尾斜杠，`target` 以上游路径开头（含查询串由调用方保留）。
    Proxy { base: String, target: String },
    /// 命中 API 命名空间但无对应反代 → 404（不回落 SPA）。
    UnknownApi,
    /// 静态挂载：`dir` 已解析为绝对路径；`rest` 为挂载内相对路径（空或 `/...`）。
    Static {
        dir: PathBuf,
        rest: String,
        spa: bool,
        index: String,
    },
    /// 无匹配 → 404。
    NotFound,
}

#[derive(Debug, Clone)]
pub struct ResolvedStatic {
    /// 规范化挂载前缀（根挂载为 `/`）。
    pub mount: String,
    pub dir: PathBuf,
    pub spa: bool,
    pub index: String,
}

#[derive(Debug, Clone)]
pub struct ResolvedProxy {
    pub mount: String,
    pub match_kind: ProxyMatch,
    pub base: String,
    /// 仅 prefix：有效 strip（缺省 = mount）。
    pub strip: Option<String>,
    /// 仅 prefix：剥前缀后补回。
    pub add_prefix: String,
    /// 仅 exact：上游精确路径。
    pub target: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct RouteTable {
    pub api_prefixes: Vec<String>,
    pub static_mounts: Vec<ResolvedStatic>,
    pub proxies: Vec<ResolvedProxy>,
    pub shell_dir: PathBuf,
}

impl RouteTable {
    /// 从加载后的 `LauncherConfig` + 活动 profile 构建（生效上游由 profile 覆盖）。
    pub fn from_launcher_config(
        config_path: &Path,
        config: &LauncherConfig,
        profile: Option<&str>,
    ) -> Self {
        let base_dir = config_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));

        let upstreams: BTreeMap<String, String> = effective_upstreams(config, profile)
            .into_iter()
            .map(|(name, base)| (name, base.trim().trim_end_matches('/').to_string()))
            .collect();

        let static_mounts = config
            .host
            .static_mounts
            .iter()
            .map(|entry| ResolvedStatic {
                mount: normalize_mount(&entry.mount),
                dir: resolve_dir(&base_dir, &entry.dir),
                spa: entry.spa,
                index: entry.index.clone(),
            })
            .collect();

        let proxies = config
            .host
            .proxies
            .iter()
            .map(|rule| ResolvedProxy {
                mount: normalize_mount(&rule.mount),
                match_kind: rule.match_kind,
                base: upstreams
                    .get(&rule.upstream)
                    .cloned()
                    .unwrap_or_default(),
                strip: match rule.match_kind {
                    ProxyMatch::Prefix => Some(
                        rule.strip
                            .clone()
                            .unwrap_or_else(|| rule.mount.clone()),
                    ),
                    ProxyMatch::Exact => None,
                },
                add_prefix: rule.add_prefix.clone().unwrap_or_default(),
                target: rule.target.clone(),
            })
            .collect();

        let shell_dir = resolve_dir(
            &base_dir,
            config.shell.dir.as_deref().unwrap_or("shell"),
        );

        Self {
            api_prefixes: config.host.api_prefixes.clone(),
            static_mounts,
            proxies,
            shell_dir,
        }
    }

    /// 路由决策（纯函数，便于单测）：
    /// 1) 反代（按声明顺序，首个命中生效；exact 精确匹配，prefix 按路径段边界）；
    /// 2) API 命名空间（任一 `api_prefixes` 边界命中 → 404）；
    /// 3) 静态（命中且 mount 最长者；根挂载 `/` 兜底）；
    /// 4) 404。
    pub fn decide(&self, path: &str) -> RouteDecision {
        for rule in &self.proxies {
            match rule.match_kind {
                ProxyMatch::Exact => {
                    if path == rule.mount {
                        let target = rule.target.clone().unwrap_or_else(|| "/".to_string());
                        return RouteDecision::Proxy {
                            base: rule.base.clone(),
                            target,
                        };
                    }
                }
                ProxyMatch::Prefix => {
                    let strip = rule.strip.as_deref().unwrap_or(&rule.mount);
                    let Some(rest) = boundary_strip(path, strip) else {
                        continue;
                    };
                    let target = if rest.is_empty() {
                        if rule.add_prefix.is_empty() {
                            "/".to_string()
                        } else {
                            rule.add_prefix.clone()
                        }
                    } else {
                        format!("{}{}", rule.add_prefix, rest)
                    };
                    return RouteDecision::Proxy {
                        base: rule.base.clone(),
                        target,
                    };
                }
            }
        }

        if self
            .api_prefixes
            .iter()
            .any(|prefix| boundary_match(path, prefix))
        {
            return RouteDecision::UnknownApi;
        }

        let mut best: Option<(&ResolvedStatic, String)> = None;
        for mount in &self.static_mounts {
            let rest = if mount.mount == "/" {
                if path.starts_with('/') {
                    Some(path.to_string())
                } else {
                    None
                }
            } else {
                strip_prefix_boundary(path, &mount.mount).map(str::to_string)
            };
            if let Some(rest) = rest {
                let better = best
                    .as_ref()
                    .map(|(current, _)| mount.mount.len() > current.mount.len())
                    .unwrap_or(true);
                if better {
                    best = Some((mount, rest));
                }
            }
        }
        if let Some((mount, rest)) = best {
            return RouteDecision::Static {
                dir: mount.dir.clone(),
                rest,
                spa: mount.spa,
                index: mount.index.clone(),
            };
        }
        RouteDecision::NotFound
    }
}

fn normalize_mount(mount: &str) -> String {
    let trimmed = mount.trim();
    if trimmed.len() > 1 {
        trimmed.trim_end_matches('/').to_string()
    } else {
        trimmed.to_string()
    }
}

fn resolve_dir(base_dir: &Path, value: &str) -> PathBuf {
    let path = PathBuf::from(value);
    if path.is_absolute() {
        path
    } else {
        base_dir.join(value.trim_start_matches('/'))
    }
}

/// 路径段边界匹配：`/hmi` 命中 `/hmi`、`/hmi/x`，不命中 `/hmix`；`/` 命中任意绝对路径。
pub fn boundary_match(path: &str, prefix: &str) -> bool {
    boundary_strip(path, prefix).is_some()
}

/// 路径段边界剥前缀。根前缀 `/` 返回原路径（保持前导 `/`）；其余返回剩余部分（空或 `/...`）。
pub fn boundary_strip<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    if prefix == "/" {
        return path.starts_with('/').then_some(path);
    }
    strip_prefix_boundary(path, prefix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boundary_semantics() {
        assert!(boundary_match("/hmi", "/hmi"));
        assert!(boundary_match("/hmi/", "/hmi"));
        assert!(boundary_match("/hmi/x", "/hmi"));
        assert!(!boundary_match("/hmix", "/hmi"));
        assert!(boundary_match("/any", "/"));
        assert_eq!(boundary_strip("/hmi/x", "/hmi"), Some("/x"));
        assert_eq!(boundary_strip("/hmi", "/hmi"), Some(""));
        assert_eq!(boundary_strip("/any", "/"), Some("/any"));
    }
}
