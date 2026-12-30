package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"strconv"
	"strings"
	"time"
)

var httpClient = &http.Client{Timeout: 10 * time.Second}

// requestJSON 发一次 JSON 请求；body 为 nil 表示无请求体，[]byte 原样发送，其余 json.Marshal。
func requestJSON(method, base, path string, body any, bearer string) (int, []byte, error) {
	var reader io.Reader
	if body != nil {
		switch payload := body.(type) {
		case []byte:
			reader = bytes.NewReader(payload)
		case json.RawMessage:
			reader = bytes.NewReader(payload)
		default:
			encoded, err := json.Marshal(body)
			if err != nil {
				return 0, nil, fmt.Errorf("编码请求体失败：%w", err)
			}
			reader = bytes.NewReader(encoded)
		}
	}
	url := strings.TrimRight(base, "/") + path
	req, err := http.NewRequest(method, url, reader)
	if err != nil {
		return 0, nil, err
	}
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	if bearer != "" {
		req.Header.Set("Authorization", "Bearer "+bearer)
	}
	resp, err := httpClient.Do(req)
	if err != nil {
		return 0, nil, err
	}
	defer resp.Body.Close()
	data, err := io.ReadAll(resp.Body)
	if err != nil {
		return 0, nil, err
	}
	return resp.StatusCode, data, nil
}

// probeRequest 发一次带 `X-Access-Key` 头的 GET（accesskey 探活用；无请求体）。
func probeRequest(method, base, path, accessKey string) (int, []byte, error) {
	req, err := http.NewRequest(method, strings.TrimRight(base, "/")+path, nil)
	if err != nil {
		return 0, nil, err
	}
	if accessKey != "" {
		req.Header.Set("X-Access-Key", accessKey)
	}
	resp, err := httpClient.Do(req)
	if err != nil {
		return 0, nil, err
	}
	defer resp.Body.Close()
	data, err := io.ReadAll(resp.Body)
	return resp.StatusCode, data, err
}

// login：200 → (token, true)；401 → ("", false)；其他/连接失败 → error。
func login(base, username, password string) (string, bool, error) {
	status, body, err := requestJSON("POST", base, "/api/v1/user/login",
		map[string]string{"user_id": username, "pass": password}, "")
	if err != nil {
		return "", false, err
	}
	switch status {
	case 200:
		var parsed struct {
			Token string `json:"token"`
		}
		if err := json.Unmarshal(body, &parsed); err != nil {
			return "", false, fmt.Errorf("login 响应非 JSON：%w", err)
		}
		if parsed.Token == "" {
			return "", false, fmt.Errorf("login 响应缺少 token")
		}
		return parsed.Token, true, nil
	case 401:
		return "", false, nil
	default:
		return "", false, fmt.Errorf("login 返回 %d：%s", status, strings.TrimSpace(string(body)))
	}
}

func validPort(raw string) bool {
	if raw == "" {
		return false
	}
	port, err := strconv.Atoi(raw)
	return err == nil && port >= 0 && port <= 65535
}

// isLoopbackBase 与 core 的 net::is_loopback_base 同口径：只支持 http://；主机名只认
// 精确 localhost，其余须是能解析成回环 IP 的地址；端口若给出必须合法。
func isLoopbackBase(base string) bool {
	rest, ok := strings.CutPrefix(strings.TrimSpace(base), "http://")
	if !ok {
		return false
	}
	authority := rest
	if idx := strings.IndexAny(rest, "/?#"); idx >= 0 {
		authority = rest[:idx]
	}
	if authority == "" {
		return false
	}
	var host string
	if strings.HasPrefix(authority, "[") {
		end := strings.Index(authority, "]")
		if end < 0 {
			return false
		}
		host = authority[1:end]
		tail := authority[end+1:]
		if tail != "" {
			if !strings.HasPrefix(tail, ":") || !validPort(tail[1:]) {
				return false
			}
		}
	} else if idx := strings.LastIndex(authority, ":"); idx >= 0 {
		host = authority[:idx]
		if !validPort(authority[idx+1:]) {
			return false
		}
	} else {
		host = authority
	}
	if host == "" {
		return false
	}
	if strings.EqualFold(host, "localhost") {
		return true
	}
	ip := net.ParseIP(host)
	return ip != nil && ip.IsLoopback()
}
