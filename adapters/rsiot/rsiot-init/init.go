package main

import (
	"fmt"
	"os"
	"path/filepath"
	"time"
)

// cmdInit 生成 rs-iot.toml / credentials.json（幂等：已存在的文件不覆盖）。
func cmdInit(ctx *Context, v RsiotVars, opts options) int {
	if ctx.DataDir == "" {
		fmt.Fprintln(os.Stderr, "init：缺少数据目录（DESKTOP_DATA_DIR / --data-dir）")
		return 1
	}
	if err := os.MkdirAll(ctx.DataDir, 0o755); err != nil {
		fmt.Fprintf(os.Stderr, "创建数据目录 %s 失败：%v\n", ctx.DataDir, err)
		return 1
	}

	tomlPath := filepath.Join(ctx.DataDir, "rs-iot.toml")
	if _, err := os.Stat(tomlPath); err == nil {
		existing, readErr := os.ReadFile(tomlPath)
		if readErr != nil {
			fmt.Fprintf(os.Stderr, "读取 %s 失败：%v\n", tomlPath, readErr)
			return 1
		}
		if merged, changed := mergePassthrough(string(existing), v); changed {
			if err := writePrivate(tomlPath, []byte(merged)); err != nil {
				fmt.Fprintln(os.Stderr, err)
				return 1
			}
			fmt.Printf("rs-iot.toml 已存在：%s（已补齐透传键）\n", tomlPath)
		} else {
			fmt.Printf("rs-iot.toml 已存在：%s\n", tomlPath)
		}
	} else if os.IsNotExist(err) {
		secret, err := randomSecret()
		if err != nil {
			fmt.Fprintln(os.Stderr, err)
			return 1
		}
		created, err := writeNew(tomlPath, []byte(renderRsiotToml(v, ctx.DataDir, secret)))
		if err != nil {
			fmt.Fprintln(os.Stderr, err)
			return 1
		}
		if created {
			fmt.Printf("rs-iot.toml 已生成：%s\n", tomlPath)
		} else {
			fmt.Printf("rs-iot.toml 已存在：%s\n", tomlPath)
		}
	} else {
		fmt.Fprintf(os.Stderr, "检查 %s 失败：%v\n", tomlPath, err)
		return 1
	}

	// 固定口令模式（[vars.rsiot].admin_password 非空）：不生成 credentials.json、不弹口令框。
	if v.AdminPassword != "" {
		fmt.Println("固定口令模式：不生成 credentials.json")
		return 0
	}
	credPath := filepath.Join(ctx.DataDir, "credentials.json")
	if _, err := os.Stat(credPath); err == nil {
		fmt.Printf("credentials.json 已存在：%s\n", credPath)
		return 0
	} else if !os.IsNotExist(err) {
		fmt.Fprintf(os.Stderr, "检查 %s 失败：%v\n", credPath, err)
		return 1
	}
	password, err := randomPassword()
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		return 1
	}
	if err := writePrivate(credPath, []byte(renderCredentials(password, time.Now().Unix()))); err != nil {
		fmt.Fprintln(os.Stderr, err)
		return 1
	}
	fmt.Printf("credentials.json 已生成：%s\n", credPath)
	if opts.showPassword {
		fmt.Printf("%s 初始口令：%s\n", v.Username, password)
	}
	return 0
}
