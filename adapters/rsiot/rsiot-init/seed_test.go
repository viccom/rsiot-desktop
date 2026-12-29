package main

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
)

type seedCore struct {
	mu           sync.Mutex
	password     string
	models       map[string]bool
	devices      map[string]bool
	insts        map[string]bool
	screens      map[string]bool
	running      map[string]bool
	starts       int
	screenPuts   int
	modelPost409 bool
}

func newSeedCore(t *testing.T, password string) (*seedCore, *httptest.Server) {
	t.Helper()
	core := &seedCore{
		password: password,
		models:   map[string]bool{},
		devices:  map[string]bool{},
		insts:    map[string]bool{},
		screens:  map[string]bool{},
		running:  map[string]bool{},
	}
	writeKeys := func(w http.ResponseWriter, keys map[string]bool) {
		obj := map[string]any{}
		for key := range keys {
			obj[key] = map[string]any{}
		}
		data, _ := json.Marshal(obj)
		_, _ = w.Write(data)
	}
	handler := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		path := r.URL.Path
		if path == "/api/v1/user/login" {
			var req struct {
				Pass string `json:"pass"`
			}
			_ = json.NewDecoder(r.Body).Decode(&req)
			core.mu.Lock()
			ok := req.Pass == core.password
			core.mu.Unlock()
			if !ok {
				w.WriteHeader(http.StatusUnauthorized)
				return
			}
			_, _ = w.Write([]byte(`{"token":"tok"}`))
			return
		}
		if r.Header.Get("Authorization") != "Bearer tok" {
			w.WriteHeader(http.StatusUnauthorized)
			return
		}
		core.mu.Lock()
		defer core.mu.Unlock()
		switch {
		case r.Method == "GET" && path == "/api/v1/devmodels":
			writeKeys(w, core.models)
		case r.Method == "POST" && path == "/api/v1/devmodel/set":
			var obj map[string]any
			_ = json.NewDecoder(r.Body).Decode(&obj)
			id, _ := obj["model_id"].(string)
			if core.modelPost409 && !core.models[id] {
				core.models[id] = true
				w.WriteHeader(http.StatusConflict)
				return
			}
			if core.models[id] {
				w.WriteHeader(http.StatusConflict)
				return
			}
			core.models[id] = true
			_, _ = w.Write([]byte(`{}`))
		case r.Method == "GET" && path == "/api/v1/devreg":
			writeKeys(w, core.devices)
		case r.Method == "POST" && path == "/api/v1/devreg/set":
			var obj map[string]any
			_ = json.NewDecoder(r.Body).Decode(&obj)
			id, _ := obj["devid"].(string)
			core.devices[id] = true
			_, _ = w.Write([]byte(`{}`))
		case r.Method == "GET" && path == "/api/v1/insts":
			writeKeys(w, core.insts)
		case r.Method == "POST" && path == "/api/v1/inst/set":
			var req struct {
				InstID string `json:"inst_id"`
			}
			_ = json.NewDecoder(r.Body).Decode(&req)
			core.insts[req.InstID] = true
			_, _ = w.Write([]byte(`{}`))
		case r.Method == "GET" && path == "/api/v1/inststatus":
			status := map[string]string{}
			for id := range core.insts {
				if core.running[id] {
					status[id] = "running"
				} else {
					status[id] = "stopped"
				}
			}
			data, _ := json.Marshal(status)
			_, _ = w.Write(data)
		case r.Method == "POST" && path == "/api/v1/startinst":
			var req struct {
				InstID string `json:"inst_id"`
			}
			_ = json.NewDecoder(r.Body).Decode(&req)
			core.running[req.InstID] = true
			core.starts++
			_, _ = w.Write([]byte(`{}`))
		case r.Method == "GET" && path == "/api/v1/screens":
			slugs := make([]string, 0, len(core.screens))
			for slug := range core.screens {
				slugs = append(slugs, slug)
			}
			data, _ := json.Marshal(map[string]any{"screens": slugs})
			_, _ = w.Write(data)
		case r.Method == "PUT" && strings.HasPrefix(path, "/api/v1/screens/"):
			slug := strings.TrimPrefix(path, "/api/v1/screens/")
			core.screens[slug] = true
			core.screenPuts++
			_, _ = w.Write([]byte(`{}`))
		default:
			w.WriteHeader(http.StatusNotFound)
		}
	})
	server := httptest.NewServer(handler)
	t.Cleanup(server.Close)
	return core, server
}

func writeSeedDir(t *testing.T, manifest string, files map[string]string) string {
	t.Helper()
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, "manifest.json"), []byte(manifest), 0o644); err != nil {
		t.Fatal(err)
	}
	for rel, content := range files {
		path := filepath.Join(dir, filepath.FromSlash(rel))
		if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	return dir
}

const validManifest = `{
  "name": "demo",
  "title": "Demo",
  "models": [{"model_id": "m1", "name": "M1"}],
  "devices": [{"devid": "d1"}],
  "instances": [{"inst_id": "i1", "object": {"x": 1}}],
  "screens": [{"slug": "s1", "file": "screens/s1.json"}]
}`

func TestLoadSeedValidation(t *testing.T) {
	dir := writeSeedDir(t, validManifest, map[string]string{"screens/s1.json": "{}"})
	seed, err := loadSeed(dir)
	if err != nil {
		t.Fatalf("合法种子应装载成功: %v", err)
	}
	if len(seed.Screens) != 1 || seed.Screens[0].Slug != "s1" {
		t.Fatalf("screens: %+v", seed.Screens)
	}

	cases := []struct {
		name     string
		manifest string
		files    map[string]string
		needle   string
	}{
		{"unknown-field", `{"name":"d","extra":1}`, nil, "extra"},
		{"missing-name", `{"title":"x"}`, nil, "name"},
		{"bad-slug", `{"name":"d","screens":[{"slug":"Bad_Slug","file":"a.json"}]}`, map[string]string{"a.json": "{}"}, "slug"},
		{"dup-slug", `{"name":"d","screens":[{"slug":"a","file":"a.json"},{"slug":"a","file":"b.json"}]}`, map[string]string{"a.json": "{}", "b.json": "{}"}, "重复"},
		{"traversal", `{"name":"d","screens":[{"slug":"a","file":"../x.json"}]}`, nil, "越出"},
		{"absolute", `{"name":"d","screens":[{"slug":"a","file":"/etc/passwd"}]}`, nil, "越出"},
		{"oversized", `{"name":"d","screens":[{"slug":"a","file":"a.json"}]}`, map[string]string{"a.json": strings.Repeat("a", 131073)}, "上限"},
		{"invalid-json", `{"name":"d","screens":[{"slug":"a","file":"a.json"}]}`, map[string]string{"a.json": "not json"}, "JSON"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			dir := writeSeedDir(t, tc.manifest, tc.files)
			_, err := loadSeed(dir)
			if err == nil {
				t.Fatalf("应拒绝：%s", tc.manifest)
			}
			if !strings.Contains(err.Error(), tc.needle) {
				t.Fatalf("错误应含 %q，实际: %v", tc.needle, err)
			}
		})
	}
}

func TestProvisionIdempotentAndCounts(t *testing.T) {
	core, server := newSeedCore(t, "admin")
	dir := writeSeedDir(t, validManifest, map[string]string{"screens/s1.json": "{}"})
	seed, err := loadSeed(dir)
	if err != nil {
		t.Fatal(err)
	}
	var lines []string
	report, err := provision(server.URL, "admin", "admin", seed, func(line string) { lines = append(lines, line) })
	if err != nil {
		t.Fatal(err)
	}
	if !report.ok() {
		t.Fatalf("首次播种不应有错误: %v", report.Errors)
	}
	if report.ModelsCreated != 1 || report.DevicesCreated != 1 || report.InstancesCreated != 1 ||
		report.InstancesStarted != 1 || report.ScreensPut != 1 {
		t.Fatalf("首次计数不符: %+v", report)
	}
	if core.starts != 1 || core.screenPuts != 1 {
		t.Fatalf("请求次数不符: starts=%d puts=%d", core.starts, core.screenPuts)
	}
	if len(lines) != 4 {
		t.Fatalf("应输出 4 行进度: %v", lines)
	}
	if !strings.Contains(report.summary(), "模型 1 新建/0 已有") {
		t.Fatalf("summary: %s", report.summary())
	}

	// 二次播种：只补缺 → 全部已有，零写入
	report2, err := provision(server.URL, "admin", "admin", seed, func(string) {})
	if err != nil {
		t.Fatal(err)
	}
	if report2.ModelsPresent != 1 || report2.DevicesPresent != 1 || report2.InstancesPresent != 1 ||
		report2.ScreensPresent != 1 || report2.InstancesStarted != 0 || report2.ScreensPut != 0 {
		t.Fatalf("二次计数不符: %+v", report2)
	}
	if core.starts != 1 || core.screenPuts != 1 {
		t.Fatalf("幂等失败：不应再写入 starts=%d puts=%d", core.starts, core.screenPuts)
	}
}

func TestProvisionHandles409MissingIdAndRunning(t *testing.T) {
	core, server := newSeedCore(t, "admin")
	core.modelPost409 = true
	core.running["i1"] = true
	manifest := `{
  "name": "edge",
  "models": [{"model_id": "m1"}],
  "devices": [{"name": "missing-id"}],
  "instances": [{"inst_id": "i1", "object": {}}],
  "screens": []
}`
	dir := writeSeedDir(t, manifest, nil)
	seed, err := loadSeed(dir)
	if err != nil {
		t.Fatal(err)
	}
	report, err := provision(server.URL, "admin", "admin", seed, func(string) {})
	if err != nil {
		t.Fatal(err)
	}
	if report.ModelsPresent != 1 || report.ModelsCreated != 0 {
		t.Fatalf("409 应计为已有: %+v", report)
	}
	if len(report.Errors) != 1 || !strings.Contains(report.Errors[0], "devid") {
		t.Fatalf("缺 id 的设备应记错误: %v", report.Errors)
	}
	if report.InstancesCreated != 1 || report.InstancesStarted != 0 {
		t.Fatalf("已 running 的实例不应再 startinst: %+v", report)
	}
	if core.starts != 0 {
		t.Fatalf("startinst 不应被调用: %d", core.starts)
	}
	if report.ok() {
		t.Fatal("有错误时 ok() 应为 false")
	}
}

func TestCmdSeedFullFlow(t *testing.T) {
	core, server := newSeedCore(t, "admin")
	tmp := t.TempDir()
	if err := os.MkdirAll(filepath.Join(tmp, "seed", "demo"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(tmp, "seed", "demo", "manifest.json"), []byte(validManifest), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(filepath.Join(tmp, "seed", "demo", "screens"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(tmp, "seed", "demo", "screens", "s1.json"), []byte("{}"), 0o644); err != nil {
		t.Fatal(err)
	}
	ctx := &Context{
		ConfigPath: filepath.Join(tmp, "console.toml"),
		DataDir:    filepath.Join(tmp, "data"),
		Upstreams:  map[string]string{"core": server.URL},
		Vars:       map[string]any{"rsiot": map[string]any{"admin_password": "admin"}},
	}
	if code := cmdSeed(ctx, ctx.RsiotVars(), options{}); code != 0 {
		t.Fatalf("cmdSeed exit=%d", code)
	}
	if !core.models["m1"] || !core.screens["s1"] || !core.running["i1"] {
		t.Fatalf("播种未生效: models=%v screens=%v running=%v", core.models, core.screens, core.running)
	}
}

func TestCmdSeedSkipsRemoteAndMissingCredentials(t *testing.T) {
	ctx := &Context{
		DataDir:   t.TempDir(),
		Upstreams: map[string]string{"core": "http://10.0.0.1:20000"},
		Vars:      map[string]any{"rsiot": map[string]any{"admin_password": "admin"}},
	}
	if code := cmdSeed(ctx, ctx.RsiotVars(), options{}); code != 0 {
		t.Fatalf("远端核心应跳过，exit=%d", code)
	}

	t.Setenv("RSIOT_DEMO_PASS", "")
	ctx = &Context{
		ConfigPath: filepath.Join(t.TempDir(), "console.toml"),
		DataDir:    t.TempDir(),
		Upstreams:  map[string]string{"core": "http://127.0.0.1:1"},
		Vars:       map[string]any{"rsiot": map[string]any{}},
	}
	if code := cmdSeed(ctx, ctx.RsiotVars(), options{}); code != 1 {
		t.Fatalf("无凭据应失败，exit=%d", code)
	}

	t.Setenv("RSIOT_DEMO_PASS", "env-pass")
	user, pass, ok := seedCredentials(ctx, ctx.RsiotVars())
	if !ok || user != "admin" || pass != "env-pass" {
		t.Fatalf("RSIOT_DEMO_PASS 回落失败: %q %q %v", user, pass, ok)
	}
}
