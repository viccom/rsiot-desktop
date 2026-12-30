package main

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
)

// AgentAccessDoc 写进 <data_dir>/agent-access.json：Agent 接入便携包所需的最小事实。
// JSON 而非 TOML——Agent/客户端配置程序读 JSON 最省事；密钥文件 0600（writePrivate）。
type AgentAccessDoc struct {
	AccessKey  string `json:"access_key"`  // X-Access-Key / RSIOT_ACCESS_KEY
	McpCommand string `json:"mcp_command"` // stdio MCP 启动命令（含包根相对路径）
	McpEnv     string `json:"mcp_env"`     // MCP 子进程需要的 RSIOT_BASE
	RsiotBase  string `json:"rsiot_base"`  // 核心 REST 基址（MCP 与直连 REST 共用）
	Username   string `json:"username"`    // REST 登录用户（演示形态固定 admin）
	Password   string `json:"password"`    // REST 登录口令（演示形态固定口令；随机口令模式此处为空）
	Note       string `json:"note"`        // 风险提示（演示包固定凭据，生产必须改）
}

// cmdAgent：Agent 接入面 provision（`rsiot-init agent`，幂等）。
//
// 做两件事：
//  1. 若 [vars.rsiot].agent_access_key 非空：登录核心（admin 口令）→ GET accesskey 比对 →
//     不一致才 `POST /api/v1/accesskey/set`（只补缺/修复，不反复覆盖）；
//  2. 写 <data_dir>/agent-access.json（MCP 命令、RSIOT_BASE、凭据）——客户端配置直接照抄。
//
// 跳过：未配 agent_access_key（打印提示，exit 0）；远端核心（非回环，同 secure-admin 约定）。
// 失败：登录失败 / set 非 200 → exit 1（钩子侧 required=false 只告警，不阻断启动）。
func cmdAgent(ctx *Context, v RsiotVars) int {
	if strings.TrimSpace(v.AgentAccessKey) == "" {
		fmt.Println("未配置 agent_access_key（[vars.rsiot]），跳过 Agent 接入面 provision")
		return 0
	}
	base, err := ctx.CoreBase(v)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		return 1
	}
	if !isLoopbackBase(base) {
		fmt.Printf("当前上游指向远端核心（%s），跳过 Agent 接入面 provision\n", base)
		return 0
	}

	// 1) 登录拿 JWT（accesskey/set 是受保护端点，走 admin 凭据）
	token, ok, err := login(base, v.Username, v.AdminPassword)
	if err != nil {
		fmt.Fprintf(os.Stderr, "Agent provision：登录核心失败：%v\n", err)
		return 1
	}
	if !ok {
		fmt.Fprintf(os.Stderr, "Agent provision：%s/%s 无法登录核心（口令已改？先跑 secure-admin）\n", v.Username, v.AdminPassword)
		return 1
	}

	// 2) 幂等判定：rs-iot 只有 /set 没有「读 accesskey」的端点（auth.rs 直通 lux GET accesskey），
	//    所以用期望 key 调一个受保护只读端点（/api/v1/sysinfo + X-Access-Key）——
	//    200 = 该 key 已生效（跳过）；401/403 = 核心 key 为空或不一致 → set（幂等，重复 set 同值无副作用）。
	if ok, err := probeAccessKey(base, v.AgentAccessKey); err != nil {
		fmt.Fprintf(os.Stderr, "Agent provision：探测 accesskey 失败：%v\n", err)
		return 1
	} else if ok {
		fmt.Println("Agent accesskey 已就位")
	} else {
		status, body, err := setAccessKey(base, token, v.AgentAccessKey)
		if err != nil {
			fmt.Fprintf(os.Stderr, "Agent provision：设置 accesskey 失败：%v\n", err)
			return 1
		}
		if status != 200 {
			fmt.Fprintf(os.Stderr, "Agent provision：accesskey/set 返回 %d：%s\n", status, strings.TrimSpace(string(body)))
			return 1
		}
		fmt.Printf("Agent accesskey 已设置（此前为空或与 [vars.rsiot] 不一致）\n")
	}

	// 3) 写 agent-access.json（内容不变时不重写，保持 mtime 稳定）
	doc := AgentAccessDoc{
		AccessKey:  v.AgentAccessKey,
		McpCommand: `bin\rs-iot.exe mcp`,
		McpEnv:     `RSIOT_BASE=` + base,
		RsiotBase:  base,
		Username:   v.Username,
		Password:   v.AdminPassword,
		Note:       "演示包固定凭据：把 access_key 当作可公开分发的演示密钥；生产环境必须先改口令并轮换 accesskey",
	}
	path := filepath.Join(ctx.DataDir, "agent-access.json")
	if err := writeAgentDocIfChanged(path, doc); err != nil {
		fmt.Fprintf(os.Stderr, "Agent provision：写 %s 失败：%v\n", path, err)
		return 1
	}
	fmt.Printf("Agent 接入凭据已写：%s（MCP: %s，env %s）\n", path, doc.McpCommand, doc.McpEnv)
	return 0
}

// probeAccessKey 用 `X-Access-Key: <key>` 调受保护只读端点 /api/v1/sysinfo：
// 200 → key 已生效；401/403 → 未生效（核心为空或不一致）。连接错误返回 error。
func probeAccessKey(base, key string) (bool, error) {
	status, _, err := probeRequest("GET", base, "/api/v1/sysinfo", key)
	if err != nil {
		return false, err
	}
	return status == 200, nil
}

// setAccessKey：POST /api/v1/accesskey/set（Bearer JWT 鉴权）。
func setAccessKey(base, token, key string) (int, []byte, error) {
	return requestJSON("POST", base, "/api/v1/accesskey/set", map[string]string{"key": key}, token)
}

// writeAgentDocIfChanged：内容不变不重写（幂等且保 mtime）；变更时 0600 原子替换。
func writeAgentDocIfChanged(path string, doc AgentAccessDoc) error {
	data, err := json.MarshalIndent(doc, "", "  ")
	if err != nil {
		return err
	}
	data = append(data, '\n')
	if old, err := os.ReadFile(path); err == nil && string(old) == string(data) {
		return nil
	}
	if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
		return err
	}
	return writePrivate(path, data)
}
