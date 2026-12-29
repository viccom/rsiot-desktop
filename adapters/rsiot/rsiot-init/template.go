package main

import (
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
)

// 核心内置弱密钥常量（rs-iot/src/config.rs）——生成值必须与之不同。
const coreDefaultWeakJWTSecret = "qwerty1234567890asdfgh1234567890"

// 随机口令字母表（无歧义：去掉 i/l/o/0/1）。
const passwordAlphabet = "abcdefghjkmnpqrstuvwxyzABCDEFGHJKMNPQRSTUVWXYZ23456789"

func randomSecret() (string, error) {
	var buf [32]byte
	if _, err := rand.Read(buf[:]); err != nil {
		return "", fmt.Errorf("生成随机密钥失败：%w", err)
	}
	return hex.EncodeToString(buf[:]), nil
}

func randomPassword() (string, error) {
	out := make([]byte, 0, 20)
	buf := make([]byte, 1)
	// 拒绝采样保证均匀分布（alphabet 长度 54，接受 < 216 的字节）。
	limit := byte(256 - (256 % len(passwordAlphabet)))
	for len(out) < 20 {
		if _, err := rand.Read(buf); err != nil {
			return "", fmt.Errorf("生成随机口令失败：%w", err)
		}
		if buf[0] >= limit {
			continue
		}
		out = append(out, passwordAlphabet[int(buf[0])%len(passwordAlphabet)])
	}
	return string(out), nil
}

// tomlBasicString 转义 TOML basic string（反斜杠/引号/控制字符）。
func tomlBasicString(s string) string {
	var b strings.Builder
	for _, r := range s {
		switch r {
		case '\\':
			b.WriteString(`\\`)
		case '"':
			b.WriteString(`\"`)
		case '\n':
			b.WriteString(`\n`)
		case '\r':
			b.WriteString(`\r`)
		case '\t':
			b.WriteString(`\t`)
		default:
			if r < 0x20 {
				b.WriteString(fmt.Sprintf(`\u%04x`, r))
			} else {
				b.WriteRune(r)
			}
		}
	}
	return b.String()
}

func passthroughLines(v RsiotVars) []string {
	var lines []string
	if v.LuaPackageCatalogURL != "" {
		lines = append(lines, fmt.Sprintf("lua_package_catalog_url = \"%s\"", tomlBasicString(v.LuaPackageCatalogURL)))
	}
	if len(v.LuaPackageVerifyKeys) > 0 {
		items := make([]string, 0, len(v.LuaPackageVerifyKeys))
		for _, key := range v.LuaPackageVerifyKeys {
			items = append(items, fmt.Sprintf("\"%s\"", tomlBasicString(key)))
		}
		lines = append(lines, fmt.Sprintf("lua_package_verify_keys = [%s]", strings.Join(items, ", ")))
	}
	if v.DevmodelCatalogURL != "" {
		lines = append(lines, fmt.Sprintf("devmodel_catalog_url = \"%s\"", tomlBasicString(v.DevmodelCatalogURL)))
	}
	if v.DevmodelCatalogToken != "" {
		lines = append(lines, fmt.Sprintf("devmodel_catalog_token = \"%s\"", tomlBasicString(v.DevmodelCatalogToken)))
	}
	if v.DevmodelProjection != "" {
		lines = append(lines, fmt.Sprintf("devmodel_projection = \"%s\"", tomlBasicString(v.DevmodelProjection)))
	}
	return lines
}

// renderRsiotToml 生成核心配置（模板与旧 core first_run::render_rsiot_toml 等价）。
func renderRsiotToml(v RsiotVars, dataDir, jwtSecret string) string {
	data := tomlBasicString(dataDir)
	var b strings.Builder
	b.WriteString("# 由 rsiot-init 生成（勿手工改回弱密钥；删除本文件可在下次启动重新生成）\n")
	b.WriteString(fmt.Sprintf("api_port = %d\n", v.APIPort))
	b.WriteString("api_bind_host = \"127.0.0.1\"\n")
	b.WriteString(fmt.Sprintf("jwt_secret = \"%s\"\n", jwtSecret))
	if lines := passthroughLines(v); len(lines) > 0 {
		b.WriteString("# 透传（vars.rsiot → 云端市场 Hub/DMP 目录源）\n")
		for _, line := range lines {
			b.WriteString(line + "\n")
		}
	}
	b.WriteString("\n[lux]\n")
	b.WriteString(fmt.Sprintf("port = %d\n", v.LuxPort))
	b.WriteString("bind_host = \"127.0.0.1\"\n")
	b.WriteString(fmt.Sprintf("data_dir = \"%s/lux\"\n", data))
	b.WriteString("\n[log]\n")
	b.WriteString(fmt.Sprintf("dir = \"%s/logs\"\n", data))
	b.WriteString("\n[mqtt]\nhost = \"\"\n")
	return b.String()
}

// mergePassthrough 把缺失的透传键插入首个 [section] 之前（保留 jwt_secret 与用户改动）。
func mergePassthrough(existing string, v RsiotVars) (string, bool) {
	lines := passthroughLines(v)
	if len(lines) == 0 {
		return existing, false
	}
	keyPresent := func(key string) bool {
		for _, line := range strings.Split(existing, "\n") {
			t := strings.TrimLeft(line, " \t")
			if strings.HasPrefix(t, key+" ") || strings.HasPrefix(t, key+"=") {
				return true
			}
		}
		return false
	}
	missing := make([]string, 0, len(lines))
	for _, line := range lines {
		key := strings.TrimSpace(strings.SplitN(line, "=", 2)[0])
		if !keyPresent(key) {
			missing = append(missing, line)
		}
	}
	if len(missing) == 0 {
		return existing, false
	}
	block := "# 透传（vars.rsiot → 云端市场 Hub/DMP 目录源）\n" + strings.Join(missing, "\n") + "\n"
	var out strings.Builder
	inserted := false
	for _, line := range strings.Split(existing, "\n") {
		if !inserted && strings.HasPrefix(strings.TrimLeft(line, " \t"), "[") {
			if out.Len() > 0 && !strings.HasSuffix(out.String(), "\n") {
				out.WriteString("\n")
			}
			out.WriteString(block)
			inserted = true
		}
		out.WriteString(line)
		out.WriteString("\n")
	}
	if !inserted {
		out.WriteString(block)
	}
	return out.String(), true
}

func renderCredentials(password string, createdAt int64) string {
	// 固定字段顺序：与旧 core 输出保持同形（username/password/created_at/applied）。
	var b strings.Builder
	b.WriteString(`{"username":"admin","password":`)
	encPassword, _ := json.Marshal(password)
	b.Write(encPassword)
	b.WriteString(fmt.Sprintf(`,"created_at":%d,"applied":false}`, createdAt))
	return b.String()
}

// writePrivate 写 0600 文件（临时文件 + rename；unix chmod 0600）。
func writePrivate(path string, data []byte) error {
	if dir := filepath.Dir(path); dir != "" {
		if err := os.MkdirAll(dir, 0o755); err != nil {
			return fmt.Errorf("创建目录 %s 失败：%w", dir, err)
		}
	}
	temp := path + ".tmp"
	if err := os.WriteFile(temp, data, 0o600); err != nil {
		return fmt.Errorf("写入 %s 失败：%w", temp, err)
	}
	_ = os.Chmod(temp, 0o600)
	if err := os.Rename(temp, path); err != nil {
		_ = os.Remove(temp)
		return fmt.Errorf("落盘 %s 失败：%w", path, err)
	}
	return nil
}

// writeNew 只在目标不存在时写入（临时文件 + rename）；返回是否新建。
func writeNew(path string, data []byte) (bool, error) {
	if _, err := os.Stat(path); err == nil {
		return false, nil
	}
	if dir := filepath.Dir(path); dir != "" {
		if err := os.MkdirAll(dir, 0o755); err != nil {
			return false, fmt.Errorf("创建目录 %s 失败：%w", dir, err)
		}
	}
	temp := path + ".tmp"
	if err := os.WriteFile(temp, data, 0o644); err != nil {
		return false, fmt.Errorf("写入 %s 失败：%w", temp, err)
	}
	if err := os.Rename(temp, path); err != nil {
		_ = os.Remove(temp)
		return false, fmt.Errorf("落盘 %s 失败：%w", path, err)
	}
	return true, nil
}
