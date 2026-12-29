//! 演示工程种子（`seed/ninescreen/`，提交物）的契约测试：
//! 1. 可被 `provision::load_seed` 装载（manifest 可解析、画面文件齐且 ≤128 KiB、slug 合法）；
//! 2. 引用自洽：设备的 model ∈ 模型、实例的 devid ∈ 设备、实例 id 唯一、点位字段齐全；
//! 3. 与 simulator-v2 的 plant 点表**不漂移**：每个模型的 tag 集合 = plant 里对应 device_type 的
//!    variables（改了 plant 忘了重跑 packaging/gen-seed.sh 时在这里红）。
//!
//! 生成链：`packaging/gen-seed.sh`（plan ← provision-rsiot-ninescreen.py --emit；画面 ← hmi-studio-v2 生成器）。

use std::collections::BTreeSet;
use std::path::PathBuf;

use rsiot_desktop_core::load_config;
use rsiot_desktop_core::provision::{load_seed, seed_dirs, SeedManifest};
use serde_json::Value;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn plant_path() -> PathBuf {
    let workspace = repo_root().parent().unwrap().to_path_buf();
    std::env::var("NINESCREEN_PLANT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| workspace.join("simulator-v2/examples/plant-demo-ninescreen.yaml"))
}

/// 极简扫描：`device_types.<name>:` 块里 `    variables:` 下的 `- { id: X, type: T, ... }` 行。
/// plant 是生成器产出的规整 YAML（每变量一行 flow mapping），不引入 yaml 依赖。
fn plant_type_vars(yaml: &str, type_name: &str) -> BTreeSet<(String, String)> {
    // 缩进即结构：device_types:(0) → <type>:(2) → variables:(4) → "- { id:, type: }"(6)
    let mut in_device_types = false;
    let mut current: Option<String> = None;
    let mut in_vars = false;
    let mut out = BTreeSet::new();
    for line in yaml.lines() {
        let indent = line.len() - line.trim_start().len();
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue; // 空行/注释不是结构（块间空行不得把 device_types 判成结束）
        }
        if indent == 0 {
            in_device_types = trimmed == "device_types:";
            current = None;
            in_vars = false;
            continue;
        }
        if !in_device_types {
            continue;
        }
        if indent == 2 {
            current = Some(trimmed.trim_end_matches(':').to_string());
            in_vars = false;
            continue;
        }
        if current.as_deref() != Some(type_name) {
            continue;
        }
        if indent == 4 && trimmed == "variables:" {
            in_vars = true;
            continue;
        }
        if in_vars && indent == 6 && trimmed.starts_with("- {") {
            let id = trimmed
                .split("id:")
                .nth(1)
                .and_then(|r| r.split(',').next())
                .map(str::trim)
                .unwrap_or("");
            let ty = trimmed
                .split("type:")
                .nth(1)
                .and_then(|r| r.split([',', '}']).next())
                .map(str::trim)
                .unwrap_or("");
            if !id.is_empty() && !ty.is_empty() {
                out.insert((id.to_string(), ty.to_string()));
            }
            continue;
        }
        if indent <= 4 {
            in_vars = false;
        }
    }
    out
}

/// plant 里 device → device_type。
fn plant_devices(yaml: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut in_devices = false;
    for line in yaml.lines() {
        match line {
            "devices:" => in_devices = true,
            "drivers:" => in_devices = false,
            l if in_devices && l.trim_start().starts_with("- {") => {
                let id = l
                    .split("id:")
                    .nth(1)
                    .and_then(|r| r.split(',').next())
                    .map(str::trim)
                    .unwrap_or("");
                let ty = l
                    .split("type:")
                    .nth(1)
                    .and_then(|r| r.split(['}', ',']).next())
                    .map(str::trim)
                    .unwrap_or("");
                out.insert(id.to_string(), ty.to_string());
            }
            _ => {}
        }
    }
    out
}

use std::collections::BTreeMap;

/// plant 类型名（f32/u16/…）→ rs-iot data_type（float/uint16/…），与 provision-rsiot-ninescreen.py 的 RS_TYPE 同表。
fn rs_data_type(ty: &str) -> &str {
    match ty {
        "f32" => "float",
        "u16" => "uint16",
        "i16" => "int16",
        "u32" => "uint32",
        "i32" => "int32",
        "bool" => "bool",
        "u8" => "uint8",
        other => other,
    }
}

const NINE_SCREENS: [&str; 9] = [
    "plant-demo",
    "solar-pv",
    "genset",
    "energy-meters",
    "pump-vsd",
    "packaging-line",
    "wtp-overview",
    "wtp-filtration",
    "wtp-highlift",
];

#[test]
fn committed_seed_loads_and_is_self_consistent() {
    let dirs = seed_dirs(
        &repo_root()
            .join("packaging/console.toml")
            .with_file_name("console.toml"),
    );
    // seed_dirs 以 console.toml 所在目录为根；仓内 console.toml 在 packaging/，种子在仓根 seed/
    let dirs = if dirs.is_empty() {
        vec![repo_root().join("seed/ninescreen")]
    } else {
        dirs
    };
    assert_eq!(dirs.len(), 1, "仓内应恰有一份种子：{dirs:?}");
    let seed = load_seed(&dirs[0]).expect("seed/ninescreen 可装载");
    let m = &seed.manifest;
    assert_eq!(m.name, "ninescreen");
    assert_eq!(m.models.len(), 7);
    assert_eq!(m.devices.len(), 7);
    assert_eq!(m.instances.len(), 3);
    let slugs: BTreeSet<&str> = seed.screens.iter().map(|(slug, _)| slug.as_str()).collect();
    assert_eq!(slugs, NINE_SCREENS.iter().copied().collect(), "九屏齐全");

    let models: BTreeSet<&str> = m
        .models
        .iter()
        .filter_map(|v| v["model_id"].as_str())
        .collect();
    assert_eq!(models.len(), 7, "model_id 齐全且唯一");
    let deveids: BTreeSet<&str> = m
        .devices
        .iter()
        .filter_map(|v| v["devid"].as_str())
        .collect();
    assert_eq!(deveids.len(), 7);
    for device in &m.devices {
        let model = device["model"].as_str().expect("device.model");
        assert!(
            models.contains(model),
            "设备 {} 引用未知模型 {model}",
            device["devid"]
        );
    }
    let mut inst_ids = BTreeSet::new();
    for instance in &m.instances {
        assert!(
            inst_ids.insert(instance.inst_id.as_str()),
            "实例 id 重复：{}",
            instance.inst_id
        );
        assert_eq!(instance.object["auto_start"], Value::Bool(true));
        assert_eq!(instance.object["app_type"], "south");
        assert!(
            instance.object["app_config"].is_object(),
            "{} 缺 app_config",
            instance.inst_id
        );
        let devices = instance.object["devices"]
            .as_array()
            .expect("instance.devices");
        assert!(!devices.is_empty(), "{} 未绑定设备", instance.inst_id);
        for device in devices {
            let devid = device["devid"].as_str().expect("device.devid");
            assert!(
                deveids.contains(devid),
                "实例 {} 引用未知设备 {devid}",
                instance.inst_id
            );
        }
    }
    for model in &m.models {
        let tags = model["tags"].as_array().expect("model.tags");
        assert!(!tags.is_empty(), "{} 无点位", model["model_id"]);
        for tag in tags {
            assert!(
                tag["name"].as_str().is_some_and(|s| !s.is_empty()),
                "{} tag 缺 name",
                model["model_id"]
            );
            assert!(
                tag["addr"].as_str().is_some_and(|s| !s.is_empty()),
                "{}.{} 缺 addr",
                model["model_id"],
                tag["name"].as_str().unwrap_or("")
            );
            assert!(
                tag["data_type"].is_string(),
                "{}.{} 缺 data_type",
                model["model_id"],
                tag["name"].as_str().unwrap_or("")
            );
        }
    }
    // 每台设备都被至少一个实例采集（否则画面没数）
    let mut collected = BTreeSet::new();
    for instance in &m.instances {
        for device in instance.object["devices"].as_array().unwrap() {
            collected.insert(device["devid"].as_str().unwrap());
        }
    }
    assert_eq!(collected, deveids, "每台设备都必须被某个实例采集");
}

#[test]
fn seed_matches_simulator_plant_point_tables() {
    let plant_path = plant_path();
    if !plant_path.is_file() {
        eprintln!(
            "skip: plant 不存在 {}（非工作区检出）",
            plant_path.display()
        );
        return;
    }
    let yaml = std::fs::read_to_string(&plant_path).unwrap();
    let devices = plant_devices(&yaml);
    assert_eq!(devices.len(), 7, "plant 设备数");
    let seed = load_seed(&repo_root().join("seed/ninescreen")).unwrap();
    let m: SeedManifest = seed.manifest;
    for device in &m.devices {
        let devid = device["devid"].as_str().unwrap();
        let type_name = devices
            .get(devid)
            .unwrap_or_else(|| panic!("plant 无设备 {devid}"));
        let expected = plant_type_vars(&yaml, type_name);
        let model_id = device["model"].as_str().unwrap();
        let model = m
            .models
            .iter()
            .find(|v| v["model_id"] == model_id)
            .expect("model");
        let actual: BTreeSet<(String, String)> = model["tags"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tag| {
                (
                    tag["name"].as_str().unwrap().to_string(),
                    tag["data_type"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        // plant 类型名（f32/u16/…）→ rs-iot data_type（float/uint16/…）
        let expected: BTreeSet<(String, String)> = expected
            .into_iter()
            .map(|(id, ty)| (id, rs_data_type(&ty).to_string()))
            .collect();
        assert_eq!(
            actual, expected,
            "种子模型 {model_id} 与 plant {type_name} 点表漂移（重跑 packaging/gen-seed.sh）"
        );
    }
    // 从站端口：实例 endpoint 的端口必须在 plant 的 drivers.*.bind 里出现（仿真器监听同一端口）。
    for instance in &m.instances {
        let endpoint = instance.object["app_config"]["endpoint"]
            .as_str()
            .unwrap_or("");
        let port = endpoint.rsplit(':').next().unwrap_or("");
        assert!(
            !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()),
            "实例 {} endpoint 非法：{endpoint}",
            instance.inst_id
        );
        assert!(
            yaml.lines()
                .any(|line| line.trim_start().starts_with("bind:")
                    && line.contains(&format!(":{port}\""))),
            "实例 {} endpoint {endpoint} 的端口 {port} 不在 plant 从站 bind 里",
            instance.inst_id
        );
    }
}

#[test]
fn screens_are_within_rs_iot_cap_and_carry_bind_targets_from_the_models() {
    let seed = load_seed(&repo_root().join("seed/ninescreen")).unwrap();
    let m = &seed.manifest;
    let mut fields = BTreeSet::new();
    for model in &m.models {
        let id = model["model_id"]
            .as_str()
            .unwrap()
            .trim_start_matches("nine-")
            .to_string();
        for tag in model["tags"].as_array().unwrap() {
            fields.insert(format!("{id}.{}", tag["name"].as_str().unwrap()));
        }
    }
    let mut bound_total = 0usize;
    for (slug, doc) in &seed.screens {
        let bytes = serde_json::to_vec(doc).unwrap().len();
        assert!(bytes <= 131_072, "{slug} {bytes} 字节超 screens 族上限");
        let items = doc["json"]
            .as_array()
            .unwrap_or_else(|| panic!("{slug} 缺 json 数组"));
        let mut bound = 0usize;
        for item in items {
            for bind in item["binds"].as_array().unwrap_or(&Vec::new()) {
                let id = bind["bind_id"].as_str().unwrap_or("");
                assert!(fields.contains(id), "{slug} 绑定了模型里不存在的点位 {id}");
                bound += 1;
            }
        }
        assert!(bound > 0, "{slug} 没有任何数据绑定");
        bound_total += bound;
    }
    assert!(bound_total > 300, "九屏绑定总数异常偏少：{bound_total}");
}

#[test]
fn packaging_console_starts_simulator_so_the_demo_has_data() {
    let text = std::fs::read_to_string(repo_root().join("packaging/console.toml")).unwrap();
    assert!(
        text.contains("required = true"),
        "仿真器须默认随核心链启动（九屏数据源）"
    );
    assert!(text.contains("plant.demo.yaml"), "仿真器演示模型须随包");
    // 仿真器配置归 simulator/ 子目录（cwd 指向它，plant 相对 cwd 解析）；根目录只留壳与配置。
    let config = load_config(&repo_root().join("packaging/console.toml")).unwrap();
    let sim = config
        .services
        .iter()
        .find(|s| s.id == "simulator")
        .expect("simulator service");
    assert_eq!(
        sim.cwd.as_deref(),
        Some("simulator"),
        "仿真器 cwd 须为 simulator/"
    );
    assert!(
        sim.args.iter().any(|a| a == "plant.demo.yaml"),
        "仿真器须加载 simulator/plant.demo.yaml：{:?}",
        sim.args
    );
}
