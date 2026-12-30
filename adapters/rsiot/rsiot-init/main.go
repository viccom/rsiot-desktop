// rsiot-init：rs-iot 适配包的初始化工具（Go 单二进制，仅标准库）。
//
// 由 console.toml 的 [[hooks]] 调用（init / secure-admin / seed），也可手动运行。
// 输入来自 core 写入的钩子上下文（DESKTOP_CONTEXT_FILE → hook-context.json）：
// vars.rsiot 为适配配置，upstreams 为生效上游（取 upstream 指定的核心基址）。
package main

import (
	"fmt"
	"os"
	"strings"
)

type options struct {
	contextPath  string
	dataDir      string
	upstream     string
	showPassword bool
	jsonOut      bool
}

func parseOptions(args []string) (options, error) {
	var opts options
	for i := 0; i < len(args); i++ {
		arg := args[i]
		takeValue := func(name string) (string, error) {
			if i+1 >= len(args) {
				return "", fmt.Errorf("%s 需要参数", name)
			}
			i++
			return args[i], nil
		}
		switch {
		case arg == "--context":
			value, err := takeValue(arg)
			if err != nil {
				return opts, err
			}
			opts.contextPath = value
		case strings.HasPrefix(arg, "--context="):
			opts.contextPath = strings.TrimPrefix(arg, "--context=")
		case arg == "--data-dir":
			value, err := takeValue(arg)
			if err != nil {
				return opts, err
			}
			opts.dataDir = value
		case strings.HasPrefix(arg, "--data-dir="):
			opts.dataDir = strings.TrimPrefix(arg, "--data-dir=")
		case arg == "--upstream":
			value, err := takeValue(arg)
			if err != nil {
				return opts, err
			}
			opts.upstream = value
		case strings.HasPrefix(arg, "--upstream="):
			opts.upstream = strings.TrimPrefix(arg, "--upstream=")
		case arg == "--show-password":
			opts.showPassword = true
		case arg == "--json":
			opts.jsonOut = true
		default:
			return opts, fmt.Errorf("未知选项 %s", arg)
		}
	}
	return opts, nil
}

func usage() {
	fmt.Fprintln(os.Stderr, `用法: rsiot-init [--context <hook-context.json>] [--data-dir <dir>] [--upstream <name>] <init|secure-admin|seed|demo> [--show-password] [--json]

  init           生成 rs-iot.toml / credentials.json（幂等；固定口令模式不写凭据）
  secure-admin   管理员口令轮换/固定口令就位（仅回环核心；远端跳过）
  seed | demo    把 seed/*/manifest.json 的模型/设备/实例/画面幂等灌进核心（只补缺不覆盖）
  agent          Agent 接入面 provision：设置演示 accesskey（[vars.rsiot].agent_access_key）并写
                 data/agent-access.json（MCP 命令 / RSIOT_BASE / 凭据；远端核心或未配 key 时跳过）`)
}

func main() {
	args := os.Args[1:]
	if len(args) == 0 {
		usage()
		os.Exit(2)
	}
	command := args[0]
	if command == "-h" || command == "--help" {
		usage()
		os.Exit(0)
	}
	opts, err := parseOptions(args[1:])
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		usage()
		os.Exit(2)
	}
	ctx, err := loadContext(opts.contextPath)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	if opts.dataDir != "" {
		ctx.DataDir = opts.dataDir
	}
	vars := ctx.RsiotVars()
	if opts.upstream != "" {
		vars.Upstream = opts.upstream
	}
	var code int
	switch command {
	case "init":
		code = cmdInit(ctx, vars, opts)
	case "secure-admin":
		code = cmdSecureAdmin(ctx, vars)
	case "seed", "demo":
		code = cmdSeed(ctx, vars, opts)
	case "agent":
		code = cmdAgent(ctx, vars)
	default:
		fmt.Fprintf(os.Stderr, "未知命令 %s\n", command)
		usage()
		code = 2
	}
	os.Exit(code)
}
