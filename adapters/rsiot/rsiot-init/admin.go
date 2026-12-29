package main

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
)

func readCredentialsFile(path string) (map[string]any, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	var value map[string]any
	if err := json.Unmarshal(data, &value); err != nil {
		return nil, fmt.Errorf("解析 %s 失败：%w", path, err)
	}
	return value, nil
}

func writeCredentialsFile(path string, value map[string]any) error {
	data, err := json.Marshal(value)
	if err != nil {
		return err
	}
	return writePrivate(path, data)
}

func changepass(base, token, username, oldPass, newPass string) error {
	status, body, err := requestJSON("POST", base, "/api/v1/user/changepass",
		map[string]string{"user_id": username, "pass": oldPass, "new_pass": newPass},
		token)
	if err != nil {
		return err
	}
	if status != 200 {
		return fmt.Errorf("changepass 返回 %d：%s", status, strings.TrimSpace(string(body)))
	}
	return nil
}

// cmdSecureAdmin：管理员口令轮换（随机模式）或固定口令就位（固定模式），幂等。
func cmdSecureAdmin(ctx *Context, v RsiotVars) int {
	base, err := ctx.CoreBase(v)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		return 1
	}
	if !isLoopbackBase(base) {
		fmt.Printf("当前上游指向远端核心（%s），跳过管理员口令处理\n", base)
		return 0
	}
	if v.AdminPassword != "" {
		return secureFixedPassword(ctx, v, base)
	}
	return secureRandomPassword(ctx, v, base)
}

func secureFixedPassword(ctx *Context, v RsiotVars, base string) int {
	if _, ok, err := login(base, v.Username, v.AdminPassword); err != nil {
		fmt.Fprintln(os.Stderr, err)
		return 1
	} else if ok {
		fmt.Printf("管理员口令已是固定值（%s/%s）\n", v.Username, v.AdminPassword)
		return 0
	}
	credPath := filepath.Join(ctx.DataDir, "credentials.json")
	value, err := readCredentialsFile(credPath)
	if err != nil {
		fmt.Fprintf(os.Stderr, "固定口令 %s/%s 与核心不一致，且无凭据文件可改回；请手工改密或删除 data/ 重建\n", v.Username, v.AdminPassword)
		return 1
	}
	oldPass, _ := value["password"].(string)
	if oldPass == "" || oldPass == v.AdminPassword {
		fmt.Fprintf(os.Stderr, "固定口令 %s/%s 与核心不一致，且无可用旧凭据可改回\n", v.Username, v.AdminPassword)
		return 1
	}
	token, ok, err := login(base, v.Username, oldPass)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		return 1
	}
	if !ok {
		fmt.Fprintln(os.Stderr, "固定口令与旧凭据口令均无法登录核心")
		return 1
	}
	if err := changepass(base, token, v.Username, oldPass, v.AdminPassword); err != nil {
		fmt.Fprintln(os.Stderr, err)
		return 1
	}
	fmt.Printf("管理员口令已重置为固定值（%s/%s）\n", v.Username, v.AdminPassword)
	return 0
}

func secureRandomPassword(ctx *Context, v RsiotVars, base string) int {
	credPath := filepath.Join(ctx.DataDir, "credentials.json")
	value, err := readCredentialsFile(credPath)
	if err != nil {
		if os.IsNotExist(err) {
			fmt.Println("无 credentials.json，无需轮换")
			return 0
		}
		fmt.Fprintln(os.Stderr, err)
		return 1
	}
	if applied, ok := value["applied"].(bool); ok && applied {
		fmt.Println("管理员初始口令此前已应用到核心")
		return 0
	}
	if _, ok := value["applied"].(string); ok {
		fmt.Println("核心管理员口令已被手动修改，credentials.json 不再有效（可删除）")
		return 0
	}
	password, _ := value["password"].(string)
	if password == "" {
		fmt.Fprintf(os.Stderr, "%s 缺少 password\n", credPath)
		return 1
	}
	// 1) 默认口令 admin 可登录 → changepass 为随机口令
	if token, ok, err := login(base, v.Username, "admin"); err != nil {
		fmt.Fprintln(os.Stderr, err)
		return 1
	} else if ok {
		if err := changepass(base, token, v.Username, "admin", password); err != nil {
			fmt.Fprintln(os.Stderr, err)
			return 1
		}
		value["applied"] = true
		if err := writeCredentialsFile(credPath, value); err != nil {
			fmt.Fprintln(os.Stderr, err)
			return 1
		}
		fmt.Println("管理员初始口令已应用到核心")
		return 0
	}
	// 2) 随机口令已可登录 → 标记已应用
	if _, ok, err := login(base, v.Username, password); err != nil {
		fmt.Fprintln(os.Stderr, err)
		return 1
	} else if ok {
		value["applied"] = true
		if err := writeCredentialsFile(credPath, value); err != nil {
			fmt.Fprintln(os.Stderr, err)
			return 1
		}
		fmt.Println("管理员初始口令此前已应用到核心")
		return 0
	}
	// 3) 都登不上 → 用户已手动改密
	value["applied"] = "manual"
	if err := writeCredentialsFile(credPath, value); err != nil {
		fmt.Fprintln(os.Stderr, err)
		return 1
	}
	fmt.Println("核心管理员口令已被手动修改，credentials.json 不再有效（可删除）")
	return 0
}
