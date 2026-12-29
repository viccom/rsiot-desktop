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

type adminMock struct {
	mu              sync.Mutex
	password        string
	changepassCalls int
}

func newAdminMock(t *testing.T, initialPassword string) (*adminMock, *httptest.Server) {
	t.Helper()
	core := &adminMock{password: initialPassword}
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
	mux.HandleFunc("/api/v1/user/changepass", func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Authorization") != "Bearer tok" {
			w.WriteHeader(http.StatusUnauthorized)
			return
		}
		var req struct {
			UserID  string `json:"user_id"`
			Pass    string `json:"pass"`
			NewPass string `json:"new_pass"`
		}
		_ = json.NewDecoder(r.Body).Decode(&req)
		core.mu.Lock()
		defer core.mu.Unlock()
		if req.Pass != core.password {
			w.WriteHeader(http.StatusUnauthorized)
			return
		}
		core.password = req.NewPass
		core.changepassCalls++
		_, _ = w.Write([]byte(`{}`))
	})
	server := httptest.NewServer(mux)
	t.Cleanup(server.Close)
	return core, server
}

func adminCtx(t *testing.T, base string, vars map[string]any) (*Context, RsiotVars) {
	t.Helper()
	ctx := &Context{
		DataDir:   t.TempDir(),
		Upstreams: map[string]string{"core": base},
		Vars:      map[string]any{"rsiot": vars},
	}
	return ctx, ctx.RsiotVars()
}

func writeCred(t *testing.T, dir string, value map[string]any) string {
	t.Helper()
	data, _ := json.Marshal(value)
	path := filepath.Join(dir, "credentials.json")
	if err := os.WriteFile(path, data, 0o600); err != nil {
		t.Fatal(err)
	}
	return path
}

func readCred(t *testing.T, path string) map[string]any {
	t.Helper()
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	var value map[string]any
	if err := json.Unmarshal(data, &value); err != nil {
		t.Fatal(err)
	}
	return value
}

func TestSecureAdminFixedPasswordAlreadySet(t *testing.T) {
	core, server := newAdminMock(t, "admin")
	ctx, vars := adminCtx(t, server.URL, map[string]any{"admin_password": "admin"})
	if code := cmdSecureAdmin(ctx, vars); code != 0 {
		t.Fatalf("exit=%d", code)
	}
	if core.changepassCalls != 0 {
		t.Fatalf("口令已就位不应调用 changepass: %d", core.changepassCalls)
	}
}

func TestSecureAdminFixedPasswordResetsOldCredential(t *testing.T) {
	core, server := newAdminMock(t, "old-random")
	ctx, vars := adminCtx(t, server.URL, map[string]any{"admin_password": "admin"})
	writeCred(t, ctx.DataDir, map[string]any{"username": "admin", "password": "old-random", "applied": false})
	if code := cmdSecureAdmin(ctx, vars); code != 0 {
		t.Fatalf("exit=%d", code)
	}
	if core.password != "admin" || core.changepassCalls != 1 {
		t.Fatalf("应重置为固定口令: password=%q calls=%d", core.password, core.changepassCalls)
	}
}

func TestSecureAdminFixedPasswordMismatchFails(t *testing.T) {
	_, server := newAdminMock(t, "something-else")
	ctx, vars := adminCtx(t, server.URL, map[string]any{"admin_password": "admin"})
	if code := cmdSecureAdmin(ctx, vars); code != 1 {
		t.Fatalf("不一致且无凭据文件应失败，exit=%d", code)
	}
}

func TestSecureAdminRandomRotatesAndMarksApplied(t *testing.T) {
	core, server := newAdminMock(t, "admin")
	ctx, vars := adminCtx(t, server.URL, map[string]any{})
	credPath := writeCred(t, ctx.DataDir, map[string]any{
		"username": "admin", "password": "RAND-pass", "applied": false,
	})
	if code := cmdSecureAdmin(ctx, vars); code != 0 {
		t.Fatalf("exit=%d", code)
	}
	if core.password != "RAND-pass" || core.changepassCalls != 1 {
		t.Fatalf("应轮换为随机口令: password=%q calls=%d", core.password, core.changepassCalls)
	}
	value := readCred(t, credPath)
	if value["applied"] != true {
		t.Fatalf("applied 应为 true: %v", value)
	}
	// 幂等：再次执行无操作
	if code := cmdSecureAdmin(ctx, vars); code != 0 {
		t.Fatalf("second exit=%d", code)
	}
	if core.changepassCalls != 1 {
		t.Fatalf("二次执行不应再改密: %d", core.changepassCalls)
	}
}

func TestSecureAdminRandomAlreadyApplied(t *testing.T) {
	core, server := newAdminMock(t, "RAND-pass")
	ctx, vars := adminCtx(t, server.URL, map[string]any{})
	credPath := writeCred(t, ctx.DataDir, map[string]any{
		"username": "admin", "password": "RAND-pass", "applied": false,
	})
	if code := cmdSecureAdmin(ctx, vars); code != 0 {
		t.Fatalf("exit=%d", code)
	}
	if core.changepassCalls != 0 {
		t.Fatalf("已应用口令不应再 changepass: %d", core.changepassCalls)
	}
	if readCred(t, credPath)["applied"] != true {
		t.Fatal("应标记 applied=true")
	}
}

func TestSecureAdminRandomManualChange(t *testing.T) {
	core, server := newAdminMock(t, "changed-by-user")
	ctx, vars := adminCtx(t, server.URL, map[string]any{})
	credPath := writeCred(t, ctx.DataDir, map[string]any{
		"username": "admin", "password": "RAND-pass", "applied": false,
	})
	if code := cmdSecureAdmin(ctx, vars); code != 0 {
		t.Fatalf("exit=%d", code)
	}
	if core.changepassCalls != 0 {
		t.Fatalf("手动改密后不应再 changepass: %d", core.changepassCalls)
	}
	value := readCred(t, credPath)
	if value["applied"] != "manual" {
		t.Fatalf("applied 应为 manual: %v", value)
	}
}

func TestSecureAdminSkipsRemoteCore(t *testing.T) {
	ctx := &Context{
		DataDir:   t.TempDir(),
		Upstreams: map[string]string{"core": "http://10.0.0.1:20000"},
		Vars:      map[string]any{"rsiot": map[string]any{"admin_password": "admin"}},
	}
	if code := cmdSecureAdmin(ctx, ctx.RsiotVars()); code != 0 {
		t.Fatalf("远端核心应跳过并返回 0，exit=%d", code)
	}
}

func TestSecureAdminNoCredentialsIsOk(t *testing.T) {
	_, server := newAdminMock(t, "admin")
	ctx, vars := adminCtx(t, server.URL, map[string]any{})
	if code := cmdSecureAdmin(ctx, vars); code != 0 {
		t.Fatalf("无 credentials.json 应直接返回 0，exit=%d", code)
	}
	_ = strings.TrimSpace("")
}
