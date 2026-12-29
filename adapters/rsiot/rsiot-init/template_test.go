package main

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestRandomSecretAndPassword(t *testing.T) {
	secret, err := randomSecret()
	if err != nil {
		t.Fatal(err)
	}
	if len(secret) != 64 {
		t.Fatalf("secret 长度应为 64 hex，实际 %d", len(secret))
	}
	if secret == coreDefaultWeakJWTSecret {
		t.Fatal("secret 不得等于核心弱常量")
	}
	p1, err := randomPassword()
	if err != nil {
		t.Fatal(err)
	}
	p2, err := randomPassword()
	if err != nil {
		t.Fatal(err)
	}
	if len(p1) != 20 || p1 == p2 {
		t.Fatalf("口令应为 20 位且每次不同: %q %q", p1, p2)
	}
	for _, r := range p1 {
		if !strings.ContainsRune(passwordAlphabet, r) {
			t.Fatalf("口令含字母表外字符 %q: %q", r, p1)
		}
	}
}

func TestRenderRsiotTomlMatchesLegacyShape(t *testing.T) {
	v := RsiotVars{
		APIPort:              21000,
		LuxPort:              21001,
		LuaPackageCatalogURL: "https://example.test/catalog",
		LuaPackageVerifyKeys: []string{"k1", "k2"},
		DevmodelCatalogURL:   "https://models.example.test",
		DevmodelCatalogToken: "TOKEN",
		DevmodelProjection:   "rs-iot-edge@3",
	}
	out := renderRsiotToml(v, "/data/dir", "abc123")
	for _, want := range []string{
		"api_port = 21000\n",
		"api_bind_host = \"127.0.0.1\"\n",
		"jwt_secret = \"abc123\"\n",
		"lua_package_catalog_url = \"https://example.test/catalog\"\n",
		"lua_package_verify_keys = [\"k1\", \"k2\"]\n",
		"devmodel_catalog_token = \"TOKEN\"\n",
		"devmodel_projection = \"rs-iot-edge@3\"\n",
		"[lux]\nport = 21001\nbind_host = \"127.0.0.1\"\ndata_dir = \"/data/dir/lux\"\n",
		"[log]\ndir = \"/data/dir/logs\"\n",
		"[mqtt]\nhost = \"\"\n",
	} {
		if !strings.Contains(out, want) {
			t.Errorf("rs-iot.toml 缺片段 %q:\n%s", want, out)
		}
	}
	// 透传键必须在第一个 [section] 之前（顶层扁平键）
	firstSection := strings.Index(out, "\n[lux]")
	if strings.Index(out, "devmodel_catalog_token") > firstSection {
		t.Errorf("透传键落到了 [section] 之后:\n%s", out)
	}
}

func TestMergePassthroughInsertsBeforeFirstSection(t *testing.T) {
	existing := "# 用户注释\napi_port = 21000\njwt_secret = \"user-secret\"\n\n[lux]\nport = 21001\n"
	v := RsiotVars{
		DevmodelCatalogURL:   "https://models.example.test",
		DevmodelCatalogToken: "TOKEN",
	}
	merged, changed := mergePassthrough(existing, v)
	if !changed {
		t.Fatal("应插入缺失的透传键")
	}
	if !strings.Contains(merged, "jwt_secret = \"user-secret\"") {
		t.Fatalf("不得改动用户已有键:\n%s", merged)
	}
	idxKey := strings.Index(merged, "devmodel_catalog_url")
	idxSection := strings.Index(merged, "[lux]")
	if idxKey < 0 || idxSection < 0 || idxKey > idxSection {
		t.Fatalf("透传键应插在首个 [section] 之前:\n%s", merged)
	}
	// 再次合并 → 无变化
	if _, changed := mergePassthrough(merged, v); changed {
		t.Fatal("键已存在时不应再改")
	}
}

func TestRenderCredentialsShape(t *testing.T) {
	out := renderCredentials("p@ss", 123)
	var parsed map[string]any
	if err := json.Unmarshal([]byte(out), &parsed); err != nil {
		t.Fatalf("credentials 非 JSON: %v (%s)", err, out)
	}
	if parsed["username"] != "admin" || parsed["password"] != "p@ss" || parsed["applied"] != false {
		t.Fatalf("字段不符: %v", parsed)
	}
}

func TestWritePrivateMode(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "credentials.json")
	if err := writePrivate(path, []byte("{}")); err != nil {
		t.Fatal(err)
	}
	info, err := os.Stat(path)
	if err != nil {
		t.Fatal(err)
	}
	if info.Mode().Perm()&0o077 != 0 {
		t.Fatalf("凭据文件应为 0600，实际 %o", info.Mode().Perm())
	}
}
