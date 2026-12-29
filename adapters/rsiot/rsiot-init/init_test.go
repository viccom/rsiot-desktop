package main

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestInitRandomPasswordIsIdempotent(t *testing.T) {
	dir := t.TempDir()
	ctx := &Context{DataDir: dir, Upstreams: map[string]string{}, Vars: map[string]any{}}
	v := ctx.RsiotVars()
	if code := cmdInit(ctx, v, options{}); code != 0 {
		t.Fatalf("init exit=%d", code)
	}
	tomlPath := filepath.Join(dir, "rs-iot.toml")
	credPath := filepath.Join(dir, "credentials.json")
	tomlData, err := os.ReadFile(tomlPath)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(tomlData), "jwt_secret = \"") {
		t.Fatalf("缺 jwt_secret:\n%s", tomlData)
	}
	credData, err := os.ReadFile(credPath)
	if err != nil {
		t.Fatal(err)
	}
	var cred map[string]any
	if err := json.Unmarshal(credData, &cred); err != nil {
		t.Fatalf("credentials 非法 JSON: %v", err)
	}
	if cred["applied"] != false || cred["password"] == "" {
		t.Fatalf("凭据内容不符: %v", cred)
	}
	// 用户手改 + 二次 init 不得覆盖
	edited := string(tomlData) + "\n# user edit\n"
	if err := os.WriteFile(tomlPath, []byte(edited), 0o644); err != nil {
		t.Fatal(err)
	}
	if code := cmdInit(ctx, v, options{}); code != 0 {
		t.Fatalf("second init exit=%d", code)
	}
	again, _ := os.ReadFile(tomlPath)
	if !strings.Contains(string(again), "# user edit") {
		t.Fatal("二次 init 覆盖了用户改动")
	}
	credAgain, _ := os.ReadFile(credPath)
	if string(credAgain) != string(credData) {
		t.Fatal("二次 init 不得重写已有凭据")
	}
}

func TestInitFixedPasswordWritesNoCredentials(t *testing.T) {
	dir := t.TempDir()
	ctx := &Context{
		DataDir: dir,
		Vars:    map[string]any{"rsiot": map[string]any{"admin_password": "admin"}},
	}
	v := ctx.RsiotVars()
	if code := cmdInit(ctx, v, options{}); code != 0 {
		t.Fatalf("init exit=%d", code)
	}
	if _, err := os.Stat(filepath.Join(dir, "rs-iot.toml")); err != nil {
		t.Fatal("应生成 rs-iot.toml")
	}
	if _, err := os.Stat(filepath.Join(dir, "credentials.json")); !os.IsNotExist(err) {
		t.Fatal("固定口令模式不得生成 credentials.json")
	}
}

func TestInitMergesPassthroughIntoExisting(t *testing.T) {
	dir := t.TempDir()
	existing := "api_port = 21000\njwt_secret = \"keep-me\"\n\n[lux]\nport = 21001\n"
	if err := os.WriteFile(filepath.Join(dir, "rs-iot.toml"), []byte(existing), 0o644); err != nil {
		t.Fatal(err)
	}
	ctx := &Context{
		DataDir: dir,
		Vars: map[string]any{"rsiot": map[string]any{
			"admin_password":       "admin",
			"devmodel_catalog_url": "https://models.example.test",
		}},
	}
	v := ctx.RsiotVars()
	if code := cmdInit(ctx, v, options{}); code != 0 {
		t.Fatalf("init exit=%d", code)
	}
	data, _ := os.ReadFile(filepath.Join(dir, "rs-iot.toml"))
	text := string(data)
	if !strings.Contains(text, "jwt_secret = \"keep-me\"") {
		t.Fatalf("不得覆盖 jwt_secret:\n%s", text)
	}
	if !strings.Contains(text, "devmodel_catalog_url = \"https://models.example.test\"") {
		t.Fatalf("应补齐透传键:\n%s", text)
	}
	if strings.Index(text, "devmodel_catalog_url") > strings.Index(text, "[lux]") {
		t.Fatalf("透传键应插在首个 [section] 之前:\n%s", text)
	}
}

func TestLoadContextAndVarsDefaults(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "hook-context.json")
	payload := map[string]any{
		"config_path": filepath.Join(dir, "console.toml"),
		"data_dir":    filepath.Join(dir, "data"),
		"state_dir":   filepath.Join(dir, ".state"),
		"log_dir":     filepath.Join(dir, ".state/logs"),
		"profile":     "local",
		"host_base":   "http://127.0.0.1:21010",
		"upstreams":   map[string]string{"core": "http://127.0.0.1:21000/"},
		"vars": map[string]any{"rsiot": map[string]any{
			"api_port":                22000,
			"lua_package_verify_keys": []any{"k1", "k2"},
			"devmodel_catalog_url":    "https://m",
			"admin_password":          "admin",
			"seed_dir":                "seeds",
		}},
	}
	data, _ := json.Marshal(payload)
	if err := os.WriteFile(path, data, 0o600); err != nil {
		t.Fatal(err)
	}
	ctx, err := loadContext(path)
	if err != nil {
		t.Fatal(err)
	}
	v := ctx.RsiotVars()
	if v.APIPort != 22000 || v.LuxPort != 22001 {
		t.Fatalf("端口解析不符: %+v", v)
	}
	if v.Username != "admin" || v.AdminPassword != "admin" || v.SeedDir != "seeds" {
		t.Fatalf("缺省/覆盖不符: %+v", v)
	}
	if len(v.LuaPackageVerifyKeys) != 2 || v.LuaPackageVerifyKeys[1] != "k2" {
		t.Fatalf("数组解析不符: %+v", v.LuaPackageVerifyKeys)
	}
	if v.Upstream != "core" {
		t.Fatalf("upstream 缺省应为 core: %q", v.Upstream)
	}
	base, err := ctx.CoreBase(v)
	if err != nil {
		t.Fatal(err)
	}
	if base != "http://127.0.0.1:21000" {
		t.Fatalf("CoreBase 应去尾斜杠: %q", base)
	}
}

func TestIsLoopbackBase(t *testing.T) {
	for _, base := range []string{
		"http://127.0.0.1:21000",
		"http://localhost:21000",
		"http://[::1]:21000",
		"http://127.0.0.1",
		"http://127.0.0.1:21000/",
	} {
		if !isLoopbackBase(base) {
			t.Errorf("应判回环: %s", base)
		}
	}
	for _, base := range []string{
		"http://10.0.0.1:20000",
		"http://127.evil.com:21000",
		"https://127.0.0.1:21000",
		"http://127.0.0.1:notaport",
		"garbage",
		"",
	} {
		if isLoopbackBase(base) {
			t.Errorf("不应判回环: %s", base)
		}
	}
}
