package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
)

// rs-iot screens 族单文档上限（128 KiB 契约，routes_meta.rs::MAX_DOC_BYTES）。
const maxScreenDocBytes = 131072

var screenSlugPattern = regexp.MustCompile(`^[a-z0-9][a-z0-9-]{0,63}$`)

type SeedManifest struct {
	Name      string            `json:"name"`
	Title     string            `json:"title"`
	Models    []json.RawMessage `json:"models"`
	Devices   []json.RawMessage `json:"devices"`
	Instances []SeedInstance    `json:"instances"`
	Screens   []SeedScreen      `json:"screens"`
}

type SeedInstance struct {
	InstID string          `json:"inst_id"`
	Object json.RawMessage `json:"object"`
}

type SeedScreen struct {
	Slug string `json:"slug"`
	File string `json:"file"`
}

type LoadedScreen struct {
	Slug string
	Doc  json.RawMessage
}

type LoadedSeed struct {
	Dir      string
	Manifest SeedManifest
	Screens  []LoadedScreen
}

type ProvisionReport struct {
	Name             string   `json:"name"`
	ModelsCreated    int      `json:"models_created"`
	ModelsPresent    int      `json:"models_present"`
	DevicesCreated   int      `json:"devices_created"`
	DevicesPresent   int      `json:"devices_present"`
	InstancesCreated int      `json:"instances_created"`
	InstancesPresent int      `json:"instances_present"`
	InstancesStarted int      `json:"instances_started"`
	ScreensPut       int      `json:"screens_put"`
	ScreensPresent   int      `json:"screens_present"`
	Errors           []string `json:"errors"`
}

func (r *ProvisionReport) ok() bool { return len(r.Errors) == 0 }

func (r *ProvisionReport) summary() string {
	tail := ""
	if len(r.Errors) > 0 {
		tail = fmt.Sprintf("；%d 项失败", len(r.Errors))
	}
	return fmt.Sprintf(
		"模型 %d 新建/%d 已有，设备 %d 新建/%d 已有，实例 %d 新建/%d 已有/%d 启动，画面 %d 落库/%d 已有%s",
		r.ModelsCreated, r.ModelsPresent,
		r.DevicesCreated, r.DevicesPresent,
		r.InstancesCreated, r.InstancesPresent, r.InstancesStarted,
		r.ScreensPut, r.ScreensPresent, tail,
	)
}

func safeRelativeFile(p string) bool {
	if p == "" || strings.Contains(p, "\\") || strings.HasPrefix(p, "/") {
		return false
	}
	if len(p) >= 2 && p[1] == ':' {
		return false
	}
	for _, part := range strings.Split(p, "/") {
		if part == "" || part == "." || part == ".." {
			return false
		}
	}
	return true
}

func loadSeed(dir string) (*LoadedSeed, error) {
	manifestPath := filepath.Join(dir, "manifest.json")
	data, err := os.ReadFile(manifestPath)
	if err != nil {
		return nil, fmt.Errorf("读取 %s 失败：%w", manifestPath, err)
	}
	decoder := json.NewDecoder(bytes.NewReader(data))
	decoder.DisallowUnknownFields()
	var manifest SeedManifest
	if err := decoder.Decode(&manifest); err != nil {
		return nil, fmt.Errorf("解析 %s 失败：%w", manifestPath, err)
	}
	if manifest.Name == "" {
		return nil, fmt.Errorf("解析 %s 失败：缺少 name 字段", manifestPath)
	}
	seed := &LoadedSeed{Dir: dir, Manifest: manifest}
	seen := map[string]bool{}
	for _, screen := range manifest.Screens {
		if !screenSlugPattern.MatchString(screen.Slug) {
			return nil, fmt.Errorf("画面 slug 不符合 rs-iot 词法（小写字母/数字开头，小写字母/数字/-，≤64）：%q", screen.Slug)
		}
		if seen[screen.Slug] {
			return nil, fmt.Errorf("画面 slug 重复：%q", screen.Slug)
		}
		seen[screen.Slug] = true
		if !safeRelativeFile(screen.File) {
			return nil, fmt.Errorf("画面文件越出种子目录：%q（seed dir %q）", screen.File, dir)
		}
		path := filepath.Join(dir, filepath.FromSlash(screen.File))
		doc, err := os.ReadFile(path)
		if err != nil {
			return nil, fmt.Errorf("读取画面 %s 失败：%w", screen.File, err)
		}
		if len(doc) > maxScreenDocBytes {
			return nil, fmt.Errorf("画面 %s %d 字节超过 screens 族上限 %d（PUT 必 413）", screen.Slug, len(doc), maxScreenDocBytes)
		}
		if !json.Valid(doc) {
			return nil, fmt.Errorf("画面 %s 不是合法 JSON", screen.Slug)
		}
		seed.Screens = append(seed.Screens, LoadedScreen{Slug: screen.Slug, Doc: json.RawMessage(doc)})
	}
	return seed, nil
}

// seedDirs 列出 seedRoot 下含 manifest.json 的子目录（按名排序）。
func seedDirs(seedRoot string) []string {
	entries, err := os.ReadDir(seedRoot)
	if err != nil {
		return nil
	}
	var dirs []string
	for _, entry := range entries {
		if !entry.IsDir() {
			continue
		}
		dir := filepath.Join(seedRoot, entry.Name())
		if info, err := os.Stat(filepath.Join(dir, "manifest.json")); err == nil && !info.IsDir() {
			dirs = append(dirs, dir)
		}
	}
	sort.Strings(dirs)
	return dirs
}

func objectKeys(body []byte, what string) (map[string]bool, error) {
	var raw map[string]json.RawMessage
	if err := json.Unmarshal(body, &raw); err != nil {
		return nil, fmt.Errorf("%s 响应非 JSON：%w", what, err)
	}
	keys := make(map[string]bool, len(raw))
	for key := range raw {
		keys[key] = true
	}
	return keys, nil
}

func httpError(what string, status int, body []byte, id string) string {
	hint := ""
	if status == 413 {
		hint = "（超 screens 族 128 KiB 上限）"
	}
	return fmt.Sprintf("%s %s：HTTP %d%s %s", what, id, status, hint, strings.TrimSpace(string(body)))
}

func idOf(raw json.RawMessage, key, what string) (string, error) {
	var obj map[string]any
	if err := json.Unmarshal(raw, &obj); err != nil {
		return "", fmt.Errorf("%s 解析失败：%w", what, err)
	}
	if id, ok := obj[key].(string); ok {
		return id, nil
	}
	return "", fmt.Errorf("%s 缺少 %s 字段", what, key)
}

func fetchKeys(base, path, bearer, what string) (map[string]bool, error) {
	status, body, err := requestJSON("GET", base, path, nil, bearer)
	if err != nil {
		return nil, err
	}
	if status != 200 {
		return nil, fmt.Errorf("%s", httpError("读取"+what+"列表", status, body, "-"))
	}
	return objectKeys(body, what)
}

// provision 对一个核心执行播种（幂等：只补缺不覆盖）。
func provision(base, username, password string, seed *LoadedSeed, progress func(string)) (*ProvisionReport, error) {
	token, ok, err := login(base, username, password)
	if err != nil {
		return nil, err
	}
	if !ok {
		return nil, fmt.Errorf("登录核心 %s 失败（401）：用户 %s 口令无效", base, username)
	}
	bearer := token
	report := &ProvisionReport{Name: seed.Manifest.Name}
	m := &seed.Manifest

	// 1) 模型
	existing, err := fetchKeys(base, "/api/v1/devmodels", token, "devmodels")
	if err != nil {
		return nil, err
	}
	for _, raw := range m.Models {
		id, err := idOf(raw, "model_id", "模型")
		if err != nil {
			report.Errors = append(report.Errors, err.Error())
			continue
		}
		if existing[id] {
			report.ModelsPresent++
			continue
		}
		status, body, err := requestJSON("POST", base, "/api/v1/devmodel/set", raw, bearer)
		switch {
		case err != nil:
			report.Errors = append(report.Errors, fmt.Sprintf("模型 %s：%v", id, err))
		case status == 200:
			report.ModelsCreated++
		case status == 409:
			report.ModelsPresent++
		default:
			report.Errors = append(report.Errors, httpError("模型", status, body, id))
		}
	}
	progress(fmt.Sprintf("模型 %d 新建 / %d 已有", report.ModelsCreated, report.ModelsPresent))

	// 2) 设备
	existing, err = fetchKeys(base, "/api/v1/devreg", token, "devreg")
	if err != nil {
		return nil, err
	}
	for _, raw := range m.Devices {
		id, err := idOf(raw, "devid", "设备")
		if err != nil {
			report.Errors = append(report.Errors, err.Error())
			continue
		}
		if existing[id] {
			report.DevicesPresent++
			continue
		}
		status, body, err := requestJSON("POST", base, "/api/v1/devreg/set", raw, bearer)
		switch {
		case err != nil:
			report.Errors = append(report.Errors, fmt.Sprintf("设备 %s：%v", id, err))
		case status == 200:
			report.DevicesCreated++
		default:
			report.Errors = append(report.Errors, httpError("设备", status, body, id))
		}
	}
	progress(fmt.Sprintf("设备 %d 新建 / %d 已有", report.DevicesCreated, report.DevicesPresent))

	// 3) 实例（配置只补缺；运行态只对未运行的 startinst）
	existing, err = fetchKeys(base, "/api/v1/insts", token, "insts")
	if err != nil {
		return nil, err
	}
	for _, instance := range m.Instances {
		id := instance.InstID
		if existing[id] {
			report.InstancesPresent++
			continue
		}
		payload, err := json.Marshal(struct {
			InstID string          `json:"inst_id"`
			Object json.RawMessage `json:"object"`
		}{InstID: id, Object: instance.Object})
		if err != nil {
			report.Errors = append(report.Errors, fmt.Sprintf("实例 %s：编码失败：%v", id, err))
			continue
		}
		status, body, err := requestJSON("POST", base, "/api/v1/inst/set", payload, bearer)
		switch {
		case err != nil:
			report.Errors = append(report.Errors, fmt.Sprintf("实例 %s：%v", id, err))
		case status == 200:
			report.InstancesCreated++
		default:
			report.Errors = append(report.Errors, httpError("实例", status, body, id))
		}
	}
	running := map[string]any{}
	status, body, err := requestJSON("GET", base, "/api/v1/inststatus", nil, bearer)
	if err != nil {
		report.Errors = append(report.Errors, fmt.Sprintf("读取实例状态：%v", err))
	} else if status != 200 {
		report.Errors = append(report.Errors, httpError("读取实例状态", status, body, "-"))
	} else {
		_ = json.Unmarshal(body, &running)
	}
	for _, instance := range m.Instances {
		id := instance.InstID
		if state, ok := running[id].(string); ok && state == "running" {
			continue
		}
		status, body, err := requestJSON("POST", base, "/api/v1/startinst", map[string]string{"inst_id": id}, bearer)
		switch {
		case err != nil:
			report.Errors = append(report.Errors, fmt.Sprintf("启动实例 %s：%v", id, err))
		case status == 200:
			report.InstancesStarted++
		default:
			report.Errors = append(report.Errors, httpError("启动实例", status, body, id))
		}
	}
	progress(fmt.Sprintf(
		"实例 %d 新建 / %d 已有 / %d 启动",
		report.InstancesCreated, report.InstancesPresent, report.InstancesStarted,
	))

	// 4) 画面（只补缺：用户编辑过的画面绝不被种子覆盖）
	existingScreens := map[string]bool{}
	status, body, err = requestJSON("GET", base, "/api/v1/screens", nil, bearer)
	if err != nil {
		report.Errors = append(report.Errors, fmt.Sprintf("读取画面列表：%v", err))
	} else if status != 200 {
		report.Errors = append(report.Errors, httpError("读取画面列表", status, body, "-"))
	} else {
		var parsed struct {
			Screens []string `json:"screens"`
		}
		if json.Unmarshal(body, &parsed) == nil {
			for _, slug := range parsed.Screens {
				existingScreens[slug] = true
			}
		}
	}
	for _, screen := range seed.Screens {
		if existingScreens[screen.Slug] {
			report.ScreensPresent++
			continue
		}
		path := "/api/v1/screens/" + screen.Slug
		status, body, err := requestJSON("PUT", base, path, screen.Doc, bearer)
		switch {
		case err != nil:
			report.Errors = append(report.Errors, fmt.Sprintf("画面 %s：%v", screen.Slug, err))
		case status == 200:
			report.ScreensPut++
		default:
			report.Errors = append(report.Errors, httpError("画面", status, body, screen.Slug))
		}
	}
	progress(fmt.Sprintf("画面 %d 落库 / %d 已有", report.ScreensPut, report.ScreensPresent))
	return report, nil
}

func seedCredentials(ctx *Context, v RsiotVars) (string, string, bool) {
	if v.AdminPassword != "" {
		return v.Username, v.AdminPassword, true
	}
	credPath := filepath.Join(ctx.DataDir, "credentials.json")
	if value, err := readCredentialsFile(credPath); err == nil {
		if _, manual := value["applied"].(string); !manual {
			if password, _ := value["password"].(string); password != "" {
				return v.Username, password, true
			}
		}
	}
	if env := os.Getenv("RSIOT_DEMO_PASS"); env != "" {
		return "admin", env, true
	}
	return "", "", false
}

func cmdSeed(ctx *Context, v RsiotVars, opts options) int {
	base, err := ctx.CoreBase(v)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		return 1
	}
	if !isLoopbackBase(base) {
		fmt.Printf("当前上游指向远端核心（%s），跳过演示工程播种\n", base)
		return 0
	}
	username, password, ok := seedCredentials(ctx, v)
	if !ok {
		fmt.Fprintln(os.Stderr, "无可用核心凭据：credentials.json 不存在或口令已手改；请设 RSIOT_DEMO_PASS=<核心 admin 口令> 后重试")
		return 1
	}
	configDir := filepath.Dir(ctx.ConfigPath)
	seedRoot := filepath.Join(configDir, v.SeedDir)
	dirs := seedDirs(seedRoot)
	if len(dirs) == 0 {
		fmt.Fprintf(os.Stderr, "未发现演示工程种子（%s 下无 manifest.json）\n", seedRoot)
		return 1
	}
	var reports []*ProvisionReport
	var loadErrors []string
	for _, dir := range dirs {
		seed, err := loadSeed(dir)
		if err != nil {
			loadErrors = append(loadErrors, fmt.Sprintf("%s：%v", dir, err))
			continue
		}
		report, err := provision(base, username, password, seed, func(line string) {
			fmt.Printf("%s：%s\n", seed.Manifest.Name, line)
		})
		if err != nil {
			loadErrors = append(loadErrors, fmt.Sprintf("%s：%v", dir, err))
			continue
		}
		reports = append(reports, report)
	}
	failed := len(loadErrors)
	if opts.jsonOut {
		payload := map[string]any{
			"base":        base,
			"reports":     reports,
			"load_errors": loadErrors,
		}
		if len(reports) == 0 {
			payload["reports"] = []*ProvisionReport{}
		}
		if loadErrors == nil {
			payload["load_errors"] = []string{}
		}
		encoded, _ := json.MarshalIndent(payload, "", "  ")
		fmt.Println(string(encoded))
	} else {
		for _, report := range reports {
			fmt.Printf("%s（%s）：%s\n", report.Name, base, report.summary())
			for _, message := range report.Errors {
				fmt.Printf("  失败：%s\n", message)
			}
		}
		for _, message := range loadErrors {
			fmt.Printf("装载失败：%s\n", message)
		}
	}
	for _, report := range reports {
		failed += len(report.Errors)
	}
	if failed > 0 {
		return 1
	}
	return 0
}
