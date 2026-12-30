package main

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"sync"
	"testing"
)

// agentMock：模拟核心的 /api/v1/user/login 与 /api/v1/accesskey/set。
type agentMock struct {
	mu          sync.Mutex
	password    string
	accessKey   string
	setCalls    int
	lastSetKey  string
	lastSetAuth string
}

func newAgentMock(t *testing.T, password, accessKey string) (*agentMock, *httptest.Server) {
	t.Helper()
	core := &agentMock{password: password, accessKey: accessKey}
	mux := http.NewServeMux()
	mux.HandleFunc("/api/v1/user/login", func(w http.ResponseWriter, r *http.Request) {
		var req struct {
			UserID string `json:"user_id"`
			Pass   string `json:"pass"`
		}
		_ = json.NewDecoder(r.Body).Decode(&req)
		core.mu.Lock()
		ok := req.Pass == core.password
		core.mu.Unlock()
		if !ok {
			w.WriteHeader(http.StatusUnauthorized)
			return
		}
		w.Header().Set("Content-Type", "application/json")
		_, _ = w.Write([]byte(`{"token":"tok"}`))
	})
	mux.HandleFunc("/api/v1/sysinfo", func(w http.ResponseWriter, r *http.Request) {
		core.mu.Lock()
		defer core.mu.Unlock()
		// 与 rs-iot auth_middleware 同口径：X-Access-Key == 核心已设的 key（key 为空时恒 401）
		if core.accessKey == "" || r.Header.Get("X-Access-Key") != core.accessKey {
			w.WriteHeader(http.StatusUnauthorized)
			return
		}
		_, _ = w.Write([]byte(`{"status":"ok"}`))
	})
	mux.HandleFunc("/api/v1/accesskey/set", func(w http.ResponseWriter, r *http.Request) {
		core.mu.Lock()
		defer core.mu.Unlock()
		core.lastSetAuth = r.Header.Get("Authorization")
		if core.lastSetAuth != "Bearer tok" {
			w.WriteHeader(http.StatusUnauthorized)
			return
		}
		var req struct {
			Key string `json:"key"`
		}
		_ = json.NewDecoder(r.Body).Decode(&req)
		core.setCalls++
		core.lastSetKey = req.Key
		_, _ = w.Write([]byte(`{"status":"ok"}`))
	})
	return core, httptest.NewServer(mux)
}

func (m *agentMock) state() (int, string, string) {
	m.mu.Lock()
	defer m.mu.Unlock()
	return m.setCalls, m.lastSetKey, m.lastSetAuth
}

func agentTestContext(t *testing.T, base string) (*Context, RsiotVars) {
	t.Helper()
	return &Context{
		ConfigPath: filepath.Join(t.TempDir(), "console.toml"),
		DataDir:    t.TempDir(),
		Upstreams:  map[string]string{"core": base},
		Vars:       map[string]any{},
	}, RsiotVars{Username: "admin", AdminPassword: "admin", AgentAccessKey: "demo-agent-key", Upstream: "core"}
}

func TestAgentProvisionSetsAccessKey(t *testing.T) {
	core, server := newAgentMock(t, "admin", "")
	defer server.Close()
	ctx, vars := agentTestContext(t, server.URL)

	if code := cmdAgent(ctx, vars); code != 0 {
		t.Fatalf("cmdAgent rc = %d， want 0", code)
	}
	calls, key, auth := core.state()
	if calls != 1 {
		t.Fatalf("accesskey/set 调用次数 = %d, want 1", calls)
	}
	if key != "demo-agent-key" {
		t.Fatalf("设置的 key = %q, want demo-agent-key", key)
	}
	if auth != "Bearer tok" {
		t.Fatalf("鉴权头 = %q, want Bearer tok", auth)
	}
}

func TestAgentProvisionIsIdempotent(t *testing.T) {
	core, server := newAgentMock(t, "admin", "demo-agent-key")
	defer server.Close()
	ctx, vars := agentTestContext(t, server.URL)

	for i := 0; i < 2; i++ {
		if code := cmdAgent(ctx, vars); code != 0 {
			t.Fatalf("第 %d 次 cmdAgent rc = %d， want 0", i+1, code)
		}
	}
	if calls, _, _ := core.state(); calls != 0 {
		t.Fatalf("key 已就位时不应再调用 set，实际 %d 次", calls)
	}
}

func TestAgentProvisionRepairsWrongKey(t *testing.T) {
	core, server := newAgentMock(t, "admin", "stale-key")
	defer server.Close()
	ctx, vars := agentTestContext(t, server.URL)

	if code := cmdAgent(ctx, vars); code != 0 {
		t.Fatalf("cmdAgent rc = %d， want 0", code)
	}
	if _, key, _ := core.state(); key != "demo-agent-key" {
		t.Fatalf("核心里的 key 与期望不一致且未修复：%q", key)
	}
}

func TestAgentProvisionSkipsWithoutKey(t *testing.T) {
	core, server := newAgentMock(t, "admin", "")
	defer server.Close()
	ctx, vars := agentTestContext(t, server.URL)
	vars.AgentAccessKey = ""

	if code := cmdAgent(ctx, vars); code != 0 {
		t.Fatalf("未配置 key 时 rc = %d， want 0（跳过）", code)
	}
	if calls, _, _ := core.state(); calls != 0 {
		t.Fatalf("未配置 key 不应调用 set，实际 %d 次", calls)
	}
}

func TestAgentProvisionFailsOnLoginFailure(t *testing.T) {
	core, server := newAgentMock(t, "not-admin", "")
	defer server.Close()
	ctx, vars := agentTestContext(t, server.URL)

	if code := cmdAgent(ctx, vars); code == 0 {
		t.Fatal("登录失败时应返回非 0")
	}
	if calls, _, _ := core.state(); calls != 0 {
		t.Fatalf("登录失败不应调用 set，实际 %d 次", calls)
	}
}

func TestAgentProvisionRemoteCoreSkips(t *testing.T) {
	_, server := newAgentMock(t, "admin", "")
	defer server.Close()
	// 换成非回环地址：cmdAgent 应打印跳过并退出 0
	ctx, vars := agentTestContext(t, server.URL)
	ctx.Upstreams["core"] = "http://10.0.0.7:21000"

	if code := cmdAgent(ctx, vars); code != 0 {
		t.Fatalf("远端核心应跳过（rc=0），实际 %d", code)
	}
}

func TestAgentReadmeWritten(t *testing.T) {
	_, server := newAgentMock(t, "admin", "")
	defer server.Close()
	ctx, vars := agentTestContext(t, server.URL)

	if code := cmdAgent(ctx, vars); code != 0 {
		t.Fatalf("cmdAgent rc = %d", code)
	}
	data, err := os.ReadFile(filepath.Join(ctx.DataDir, "agent-access.json"))
	if err != nil {
		t.Fatalf("应写出 agent-access.json：%v", err)
	}
	var doc map[string]any
	if err := json.Unmarshal(data, &doc); err != nil {
		t.Fatalf("agent-access.json 应为 JSON：%v", err)
	}
	if doc["access_key"] != "demo-agent-key" {
		t.Fatalf("access_key = %v", doc["access_key"])
	}
	if doc["mcp_command"] == "" || doc["rsiot_base"] == "" {
		t.Fatalf("缺 mcp_command / rsiot_base 字段：%v", doc)
	}
}

func TestAgentRemoteSkipsKeepsExistingFile(t *testing.T) {
	_, server := newAgentMock(t, "admin", "")
	defer server.Close()
	ctx, vars := agentTestContext(t, server.URL)
	ctx.Upstreams["core"] = "http://10.0.0.7:21000"
	pre := filepath.Join(ctx.DataDir, "agent-access.json")
	if err := os.WriteFile(pre, []byte(`{"keep":true}`), 0o600); err != nil {
		t.Fatal(err)
	}

	if code := cmdAgent(ctx, vars); code != 0 {
		t.Fatalf("远端应跳过，rc = %d", code)
	}
	data, err := os.ReadFile(pre)
	if err != nil || string(data) != `{"keep":true}` {
		t.Fatalf("远端跳过不应动已有文件：%q %v", data, err)
	}
}
