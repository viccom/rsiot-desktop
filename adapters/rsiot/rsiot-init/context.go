package main

import (
	"encoding/json"
	"fmt"
	"os"
	"strings"
)

// Context 是 core 经 DESKTOP_CONTEXT_FILE 传入的钩子上下文（hook-context.json）。
type Context struct {
	ConfigPath string            `json:"config_path"`
	DataDir    string            `json:"data_dir"`
	StateDir   string            `json:"state_dir"`
	LogDir     string            `json:"log_dir"`
	Profile    string            `json:"profile"`
	HostBase   string            `json:"host_base"`
	Upstreams  map[string]string `json:"upstreams"`
	Vars       map[string]any    `json:"vars"`
}

// RsiotVars 是 [vars.rsiot] 的解析结果（缺省值见设计 §7.2）。
type RsiotVars struct {
	APIPort              int
	LuxPort              int
	Username             string
	AdminPassword        string
	LuaPackageCatalogURL string
	LuaPackageVerifyKeys []string
	DevmodelCatalogURL   string
	DevmodelCatalogToken string
	DevmodelProjection   string
	SeedDir              string
	Upstream             string
	AgentAccessKey       string
}

func loadContext(path string) (*Context, error) {
	if path == "" {
		path = os.Getenv("DESKTOP_CONTEXT_FILE")
	}
	var ctx Context
	if path != "" {
		data, err := os.ReadFile(path)
		if err != nil {
			return nil, fmt.Errorf("读取钩子上下文 %s 失败：%w", path, err)
		}
		if err := json.Unmarshal(data, &ctx); err != nil {
			return nil, fmt.Errorf("解析钩子上下文 %s 失败：%w", path, err)
		}
	} else {
		ctx = Context{
			ConfigPath: os.Getenv("DESKTOP_CONFIG_PATH"),
			DataDir:    os.Getenv("DESKTOP_DATA_DIR"),
			StateDir:   os.Getenv("DESKTOP_STATE_DIR"),
			LogDir:     os.Getenv("DESKTOP_LOG_DIR"),
			Profile:    os.Getenv("DESKTOP_PROFILE"),
			HostBase:   os.Getenv("DESKTOP_HOST_BASE"),
			Upstreams:  map[string]string{},
			Vars:       map[string]any{},
		}
	}
	if ctx.DataDir == "" {
		ctx.DataDir = os.Getenv("DESKTOP_DATA_DIR")
	}
	if ctx.Upstreams == nil {
		ctx.Upstreams = map[string]string{}
	}
	if ctx.Vars == nil {
		ctx.Vars = map[string]any{}
	}
	return &ctx, nil
}

func stringField(m map[string]any, key, def string) string {
	if v, ok := m[key]; ok {
		if s, ok := v.(string); ok && strings.TrimSpace(s) != "" {
			return s
		}
	}
	return def
}

func intField(m map[string]any, key string, def int) int {
	if v, ok := m[key]; ok {
		switch n := v.(type) {
		case float64:
			return int(n)
		case int:
			return n
		case json.Number:
			if parsed, err := n.Int64(); err == nil {
				return int(parsed)
			}
		}
	}
	return def
}

func stringsField(m map[string]any, key string) []string {
	v, ok := m[key]
	if !ok {
		return nil
	}
	items, ok := v.([]any)
	if !ok {
		return nil
	}
	out := make([]string, 0, len(items))
	for _, item := range items {
		if s, ok := item.(string); ok {
			out = append(out, s)
		}
	}
	return out
}

// RsiotVars 从上下文 vars.rsiot 解析适配配置（缺省值按设计 §7.2）。
func (c *Context) RsiotVars() RsiotVars {
	raw, _ := c.Vars["rsiot"].(map[string]any)
	if raw == nil {
		raw = map[string]any{}
	}
	apiPort := intField(raw, "api_port", 21000)
	luxPort := intField(raw, "lux_port", apiPort+1)
	return RsiotVars{
		APIPort:              apiPort,
		LuxPort:              luxPort,
		Username:             stringField(raw, "username", "admin"),
		AdminPassword:        stringField(raw, "admin_password", ""),
		LuaPackageCatalogURL: stringField(raw, "lua_package_catalog_url", ""),
		LuaPackageVerifyKeys: stringsField(raw, "lua_package_verify_keys"),
		DevmodelCatalogURL:   stringField(raw, "devmodel_catalog_url", ""),
		DevmodelCatalogToken: stringField(raw, "devmodel_catalog_token", ""),
		DevmodelProjection:   stringField(raw, "devmodel_projection", ""),
		SeedDir:              stringField(raw, "seed_dir", "seed"),
		Upstream:             stringField(raw, "upstream", "core"),
		AgentAccessKey:       stringField(raw, "agent_access_key", ""),
	}
}

// CoreBase 取生效上游里配置的核心基址（去尾斜杠）。
func (c *Context) CoreBase(v RsiotVars) (string, error) {
	base := strings.TrimSpace(c.Upstreams[v.Upstream])
	if base == "" {
		return "", fmt.Errorf("上下文缺少 upstreams[%s]（[host.upstreams] 未定义该上游？）", v.Upstream)
	}
	return strings.TrimRight(base, "/"), nil
}
