//! molan-monitor —— 自动检测墨澜音乐源（LX Music 音源脚本）各后端接口存活情况，
//! 生成状态报告 + 只保留存活后端的可导入音源 js。
//!
//! 流程：
//!   1. 拉上游最新脚本（git clone/fetch）
//!   2. 每个平台先「全阻断」跑一遍，拿到后端清单、后端对应的域名（自动发现，上游加了新后端也能认出来）
//!   3. 每个后端单独放行自己的域名测一遍 → alive / dead + 耗时 + 失败原因
//!   4. 写 docs/status.json、README 状态表，并把已挂后端的域名写进 blockUrls，
//!      生成 dist/墨澜_vX.Y.Z_存活版.js（原脚本一行不动，只在头部加一层配置补丁）

use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;

// ---------------------------------------------------------------- 配置

#[derive(Deserialize, Clone)]
struct UpstreamCfg {
    repo: String,
    #[serde(rename = "filePrefix")]
    file_prefix: String,
    #[serde(rename = "fileSuffix")]
    file_suffix: String,
}

#[derive(Deserialize, Clone)]
struct TestSong {
    #[serde(default)]
    id: String,
    #[serde(rename = "musicInfo", default)]
    music_info: Option<Value>,
}

#[derive(Deserialize, Clone)]
struct PlatformCfg {
    key: String,
    name: String,
    #[serde(rename = "testSong")]
    test_song: TestSong,
}

#[derive(Deserialize, Clone)]
struct Config {
    upstream: UpstreamCfg,
    quality: String,
    #[serde(rename = "requestTimeoutMs")]
    request_timeout_ms: u64,
    #[serde(rename = "overallTimeoutMs")]
    overall_timeout_ms: u64,
    #[serde(default = "d_retries")]
    retries: u32,
    #[serde(default = "d_conc")]
    concurrency: usize,
    #[serde(rename = "regionHints", default)]
    region_hints: Vec<String>,
    platforms: Vec<PlatformCfg>,
}

fn d_retries() -> u32 {
    1
}
fn d_conc() -> usize {
    6
}

// ---------------------------------------------------------------- 数据结构

#[derive(Clone, Debug)]
struct Backend {
    name: String,
    hosts: Vec<String>,
    paths: Vec<String>,
    status: String, // alive / dead / skipped
    ms: u64,
    error: Option<String>,
    note: Option<String>,
}

#[derive(Clone, Debug)]
struct PlatformRes {
    key: String,
    name: String,
    test_song: String,
    status: String, // alive / none
    backends: Vec<Backend>,
}

struct UpstreamInfo {
    version: String,
    file: String,
    commit: String,
    sha256: String,
    script_path: PathBuf,
}

// ---------------------------------------------------------------- 小工具

fn sh(cmd: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(cmd)
        .args(args)
        .output()
        .map_err(|e| format!("{} 启动失败: {}", cmd, e))?;
    if !out.status.success() {
        return Err(format!(
            "{} 失败: {}",
            cmd,
            String::from_utf8_lossy(&out.stderr).chars().take(300).collect::<String>()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

fn now_cn() -> String {
    match Command::new("date")
        .args(["+%Y-%m-%dT%H:%M:%S+08:00"])
        .env("TZ", "Asia/Shanghai")
        .output()
    {
        Ok(o) => String::from_utf8_lossy(&o.stdout).trim().to_string(),
        Err(_) => "unknown".to_string(),
    }
}

fn parse_version(name: &str, prefix: &str, suffix: &str) -> Option<Vec<u32>> {
    let rest = name.strip_prefix(prefix)?;
    let ver = rest.strip_suffix(suffix)?;
    let parts: Option<Vec<u32>> = ver.split('.').map(|x| x.parse::<u32>().ok()).collect();
    let parts = parts?;
    if parts.is_empty() {
        None
    } else {
        Some(parts)
    }
}

fn truncate(s: &str, n: usize) -> String {
    let t: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() <= n {
        t
    } else {
        let mut x: String = t.chars().take(n).collect();
        x.push('…');
        x
    }
}

fn is_region(s: &str, hints: &[String]) -> bool {
    let low = s.to_lowercase();
    hints.iter().any(|h| low.contains(&h.to_lowercase()))
}

// ---------------------------------------------------------------- 调 harness

fn harness(
    harness_path: &str,
    script: &str,
    cfg: &Config,
    platform: &str,
    id: &str,
    allow: Option<&str>,
    flags: &[&str],
    music_info: Option<&Value>,
    verify: bool,
) -> Result<Value, String> {
    let mut a: Vec<String> = vec![
        harness_path.to_string(),
        "--script".into(),
        script.to_string(),
        "--timeout".into(),
        cfg.request_timeout_ms.to_string(),
        "--overall".into(),
        cfg.overall_timeout_ms.to_string(),
    ];
    for f in flags {
        a.push((*f).to_string());
    }
    if let Some(al) = allow {
        a.push("--allow".into());
        a.push(al.to_string());
    }
    if verify {
        a.push("--verify".into());
    } else {
        a.push("--platform".into());
        a.push(platform.to_string());
        a.push("--id".into());
        a.push(id.to_string());
        a.push("--quality".into());
        a.push(cfg.quality.clone());
        if let Some(mi) = music_info {
            if !mi.is_null() {
                a.push("--music-info".into());
                a.push(mi.to_string());
            }
        }
    }
    let out = Command::new("node")
        .args(&a)
        .env("NODE_NO_WARNINGS", "1")
        .output()
        .map_err(|e| format!("node 启动失败: {}", e))?;
    let so = String::from_utf8_lossy(&out.stdout);
    let line = so
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with('{'))
        .ok_or_else(|| {
            format!(
                "探针没输出 JSON: {}",
                truncate(&String::from_utf8_lossy(&out.stderr), 160)
            )
        })?;
    serde_json::from_str::<Value>(line).map_err(|e| format!("探针 JSON 解析失败: {}", e))
}

// ---------------------------------------------------------------- 发现后端清单

fn discover(harness_path: &str, script: &str, cfg: &Config, p: &PlatformCfg) -> Vec<Backend> {
    let v = match harness(
        harness_path,
        script,
        cfg,
        &p.key,
        &p.test_song.id,
        None,
        &["--block-all"],
        p.test_song.music_info.as_ref(),
        false,
    ) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[discover {}] {}", p.key, e);
            return vec![];
        }
    };

    // 日志里的「尝试后端: <名字>」
    let mut attempts: Vec<(f64, String)> = vec![];
    if let Some(logs) = v["logs"].as_array() {
        for l in logs {
            let t = l["t"].as_f64().unwrap_or(0.0);
            let txt = l["text"].as_str().unwrap_or("");
            if let Some(pos) = txt.find("尝试后端: ") {
                let rest = &txt[pos + "尝试后端: ".len()..];
                let name = rest.split(" ID:").next().unwrap_or(rest).trim().to_string();
                if !name.is_empty() && !attempts.iter().any(|(_, n)| n == &name) {
                    attempts.push((t, name));
                }
            }
        }
    }

    let mut order: Vec<String> = vec![];
    let mut map: HashMap<String, (Vec<String>, Vec<String>)> = HashMap::new();
    for (_, n) in &attempts {
        if !map.contains_key(n) {
            order.push(n.clone());
            map.insert(n.clone(), (vec![], vec![]));
        }
    }

    // 请求按时间归到最近一次「尝试后端」上
    if let Some(reqs) = v["requests"].as_array() {
        for r in reqs {
            let t = r["t"].as_f64().unwrap_or(0.0);
            let host = r["host"].as_str().unwrap_or("").to_lowercase();
            let path = r["path"].as_str().unwrap_or("").to_string();
            if host.is_empty() {
                continue;
            }
            let mut belong: Option<&String> = None;
            for (at, name) in &attempts {
                if *at <= t {
                    belong = Some(name);
                } else {
                    break;
                }
            }
            if let Some(name) = belong {
                if let Some((hs, ps)) = map.get_mut(name) {
                    if !hs.contains(&host) {
                        hs.push(host.clone());
                    }
                    if !path.is_empty() && !ps.contains(&path) {
                        ps.push(path);
                    }
                }
            }
        }
    }

    let mut out: Vec<Backend> = vec![];
    for name in order {
        let (hosts, paths) = map.get(&name).cloned().unwrap_or_default();
        let status = if hosts.is_empty() { "skipped" } else { "pending" }.to_string();
        out.push(Backend {
            name,
            hosts,
            paths,
            status,
            ms: 0,
            error: None,
            note: None,
        });
    }
    if out.is_empty() {
        if let Some(e) = v["err"].as_str() {
            eprintln!("[discover {}] 没发现后端: {}", p.key, truncate(e, 120));
        }
    }
    out
}

// ---------------------------------------------------------------- 单后端探测

fn probe_backend(
    harness_path: &str,
    script: &str,
    cfg: &Config,
    p: &PlatformCfg,
    b: &Backend,
) -> Backend {
    let mut out = b.clone();
    if b.hosts.is_empty() {
        out.status = "skipped".into();
        out.note = Some("该后端没有直接的外部请求（降级/占位用）".into());
        return out;
    }
    let allow = b.hosts.join(",");
    let max_tries = cfg.retries + 1;
    let mut last_err = String::new();
    let mut region = false;

    for attempt in 1..=max_tries {
        let r = harness(
            harness_path,
            script,
            cfg,
            &p.key,
            &p.test_song.id,
            Some(&allow),
            &[],
            p.test_song.music_info.as_ref(),
            false,
        );
        match r {
            Ok(v) => {
                if v["ok"].as_bool().unwrap_or(false) {
                    out.status = "alive".into();
                    out.ms = v["ms"].as_u64().unwrap_or(0);
                    out.error = None;
                    out.note = None;
                    return out;
                }
                let mut err = v["err"].as_str().unwrap_or("fail").to_string();
                if let Some(logs) = v["logs"].as_array() {
                    let needle = format!("{} 失败", b.name);
                    for l in logs.iter().rev() {
                        let t = l["text"].as_str().unwrap_or("");
                        if t.contains(&needle) {
                            err = t.to_string();
                            break;
                        }
                    }
                }
                last_err = err;
            }
            Err(e) => last_err = e,
        }
        region = is_region(&last_err, &cfg.region_hints);
        if region && attempt < max_tries {
            continue; // 地区类报错多测一轮
        }
        if attempt >= max_tries {
            break;
        }
    }

    out.status = "dead".into();
    out.error = Some(truncate(&last_err, 160));
    if region {
        out.note = Some("疑似地区限制，需本机复测".into());
    }
    out
}

// ---------------------------------------------------------------- 上游脚本

fn sync_upstream(cfg: &Config, local: Option<&str>) -> Result<UpstreamInfo, String> {
    if let Some(p) = local {
        let path = PathBuf::from(p);
        let fname = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("local.js")
            .to_string();
        let version = parse_version(&fname, &cfg.upstream.file_prefix, &cfg.upstream.file_suffix)
            .map(|v| v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join("."))
            .unwrap_or_else(|| "local".into());
        let sha = sh("sha256sum", &[p])
            .unwrap_or_default()
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_string();
        return Ok(UpstreamInfo {
            version,
            file: fname,
            commit: "local".into(),
            sha256: sha,
            script_path: path,
        });
    }

    let dir = "cache/upstream";
    if PathBuf::from(dir).join(".git").exists() {
        let _ = sh("git", &["-C", dir, "fetch", "--depth", "1", "origin"]);
        sh("git", &["-C", dir, "reset", "--hard", "FETCH_HEAD"])?;
    } else {
        let _ = fs::remove_dir_all(dir);
        sh(
            "git",
            &["clone", "--depth", "1", &cfg.upstream.repo, dir],
        )?;
    }
    let commit = sh("git", &["-C", dir, "rev-parse", "HEAD"])
        .unwrap_or_default()
        .trim()
        .to_string();

    let mut best: Option<(Vec<u32>, String, PathBuf)> = None;
    for entry in fs::read_dir(dir).map_err(|e| format!("读上游目录失败: {}", e))? {
        let entry = entry.map_err(|e| format!("读上游文件失败: {}", e))?;
        let fname = entry.file_name().to_string_lossy().to_string();
        if let Some(v) = parse_version(&fname, &cfg.upstream.file_prefix, &cfg.upstream.file_suffix) {
            match &best {
                Some((bv, _, _)) if *bv >= v => {}
                _ => best = Some((v, fname, entry.path())),
            }
        }
    }
    let (ver, fname, path) = best.ok_or_else(|| "上游仓库里没找到音源脚本".to_string())?;
    let sha = sh("sha256sum", &[path.to_str().unwrap_or("")])
        .unwrap_or_default()
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_string();
    Ok(UpstreamInfo {
        version: ver.iter().map(|x| x.to_string()).collect::<Vec<_>>().join("."),
        file: fname,
        commit,
        sha256: sha,
        script_path: path,
    })
}

// ---------------------------------------------------------------- 报表

fn short_err(b: &Backend) -> String {
    let raw = b
        .error
        .clone()
        .or_else(|| b.note.clone())
        .unwrap_or_else(|| "失败".into());
    // 去掉 "[tx] 名字 失败: " 这种前缀
    let s = raw
        .rsplit("失败:")
        .next()
        .unwrap_or(&raw)
        .trim()
        .to_string();
    truncate(&s, 60).replace('|', "/")
}

fn render_table(res: &[PlatformRes], up: &UpstreamInfo, ts: &str) -> String {
    let total: usize = res.iter().map(|p| p.backends.len()).sum();
    let alive: usize = res
        .iter()
        .map(|p| p.backends.iter().filter(|b| b.status == "alive").count())
        .sum();

    let mut out = String::new();
    out.push_str(&format!(
        "> 上次自动检测：{} ｜ 上游：墨澜音乐源 v{}（`{}`）\n",
        ts,
        up.version,
        if up.commit.len() >= 7 { &up.commit[..7] } else { &up.commit }
    ));
    out.push_str(&format!("> 后端存活：**{} / {}**\n\n", alive, total));
    out.push_str("| 平台 | 测试曲 | 可用 | 后端实测 |\n|---|---|---|---|\n");

    for p in res {
        let a = p.backends.iter().filter(|b| b.status == "alive").count();
        let t = p.backends.len();
        let song = if p.test_song.is_empty() {
            "（未配置）".to_string()
        } else {
            format!("`{}`", p.test_song)
        };
        let mut cells: Vec<String> = vec![];
        for b in &p.backends {
            match b.status.as_str() {
                "alive" => cells.push(format!("可用 {}（{}ms）", b.name, b.ms)),
                "dead" => {
                    let mut s = format!("挂了 {}（{}）", b.name, short_err(b));
                    if b.note.as_deref().unwrap_or("").contains("地区") {
                        s = format!("疑似地区限制 {}（{}）", b.name, short_err(b));
                    }
                    cells.push(s);
                }
                _ => cells.push(format!(
                    "跳过 {}（{}）",
                    b.name,
                    b.note.clone().unwrap_or_else(|| "无外部请求".into())
                )),
            }
        }
        let mut detail = cells.join("<br>");
        if p.status == "none" {
            detail.push_str("<br>**本平台 0 存活：可能测试曲 ID 失效，未屏蔽任何后端**");
        }
        if p.test_song.is_empty() {
            detail = "未配置测试曲，跳过（在 `config/config.json` 里填上就行）".into();
        }
        out.push_str(&format!(
            "| {} ({}) | {} | {}/{} | {} |\n",
            p.name, p.key, song, a, t, detail
        ));
    }
    out
}

fn replace_section(readme: &str, inner: &str) -> String {
    let start = "<!--STATUS:START-->";
    let end = "<!--STATUS:END-->";
    match (readme.find(start), readme.find(end)) {
        (Some(s), Some(e)) if e > s => {
            let mut out = String::new();
            out.push_str(&readme[..s + start.len()]);
            out.push('\n');
            out.push_str(inner);
            out.push_str(&readme[e..]);
            out
        }
        _ => format!("{}\n{}\n{}\n{}\n", readme, start, inner, end),
    }
}

// ---------------------------------------------------------------- 主流程

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut local: Option<String> = None;
    let mut config_path = "config/config.json".to_string();
    let mut harness_path = "harness/probe.js".to_string();
    let mut i = 1usize;
    while i < args.len() {
        match args[i].as_str() {
            "--local" => {
                if i + 1 < args.len() {
                    local = Some(args[i + 1].clone());
                    i += 1;
                }
            }
            "--config" => {
                if i + 1 < args.len() {
                    config_path = args[i + 1].clone();
                    i += 1;
                }
            }
            "--harness" => {
                if i + 1 < args.len() {
                    harness_path = args[i + 1].clone();
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }

    let cfg_text = match fs::read_to_string(&config_path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("读配置失败 {}: {}", config_path, e);
            std::process::exit(1);
        }
    };
    let cfg: Config = match serde_json::from_str(&cfg_text) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("配置解析失败: {}", e);
            std::process::exit(1);
        }
    };

    let up = match sync_upstream(&cfg, local.as_deref()) {
        Ok(u) => u,
        Err(e) => {
            eprintln!("上游同步失败: {}", e);
            std::process::exit(1);
        }
    };
    let script_str = up.script_path.to_string_lossy().to_string();
    println!("上游脚本: v{}  {}", up.version, up.file);

    // 1) 逐平台发现后端
    let mut res: Vec<PlatformRes> = vec![];
    for p in &cfg.platforms {
        if p.test_song.id.is_empty() {
            res.push(PlatformRes {
                key: p.key.clone(),
                name: p.name.clone(),
                test_song: String::new(),
                status: "none".into(),
                backends: vec![],
            });
            continue;
        }
        let backends = discover(&harness_path, &script_str, &cfg, p);
        res.push(PlatformRes {
            key: p.key.clone(),
            name: p.name.clone(),
            test_song: p.test_song.id.clone(),
            status: "none".into(),
            backends,
        });
    }

    // 2) 合并成任务并发探测
    let mut tasks: Vec<(usize, usize)> = vec![];
    for (pi, pr) in res.iter().enumerate() {
        for (bi, b) in pr.backends.iter().enumerate() {
            if b.status == "pending" {
                tasks.push((pi, bi));
            }
        }
    }
    let total_tasks = tasks.len();
    let counter = AtomicUsize::new(0);
    let (tx, rx) = mpsc::channel::<(usize, usize, Backend)>();
    let conc = cfg.concurrency.max(1);
    {
        let script_str = script_str.clone();
        let harness_path = harness_path.clone();
        let cfg = cfg.clone();
        let res_ref = &res;
        thread::scope(|s| {
            for _ in 0..conc {
                let tx = tx.clone();
                let counter = &counter;
                let tasks = &tasks;
                let cfg = cfg.clone();
                let script_str = script_str.clone();
                let harness_path = harness_path.clone();
                s.spawn(move || loop {
                    let idx = counter.fetch_add(1, Ordering::SeqCst);
                    if idx >= tasks.len() {
                        break;
                    }
                    let (pi, bi) = tasks[idx];
                    let pcfg = &cfg.platforms[pi];
                    let b = &res_ref[pi].backends[bi];
                    let out = probe_backend(&harness_path, &script_str, &cfg, pcfg, b);
                    let _ = tx.send((pi, bi, out));
                });
            }
            drop(tx);
        });
    }
    let mut done = 0usize;
    for (pi, bi, b) in rx {
        res[pi].backends[bi] = b;
        done += 1;
        if done % 5 == 0 || done == total_tasks {
            println!("探测进度 {}/{}", done, total_tasks);
        }
    }

    for pr in res.iter_mut() {
        let alive = pr.backends.iter().filter(|b| b.status == "alive").count();
        pr.status = if alive > 0 { "alive".into() } else { "none".into() };
    }

    // 3) 算 blockUrls
    let mut alive_hosts: HashSet<String> = HashSet::new();
    let mut alive_pairs: HashSet<String> = HashSet::new();
    for pr in &res {
        for b in &pr.backends {
            if b.status != "alive" {
                continue;
            }
            for h in &b.hosts {
                alive_hosts.insert(h.clone());
                for p in &b.paths {
                    alive_pairs.insert(format!("{}{}", h, p));
                }
            }
        }
    }
    let mut block: BTreeSet<String> = BTreeSet::new();
    block.insert("verify.php".to_string());
    for pr in &res {
        if pr.status == "none" {
            continue; // 0 存活的平台不动它，免得是测试曲的问题
        }
        for b in &pr.backends {
            if b.status != "dead" {
                continue;
            }
            for h in &b.hosts {
                if !alive_hosts.contains(h) {
                    block.insert(h.clone());
                } else {
                    for p in &b.paths {
                        if p.is_empty() || p == "/" {
                            continue;
                        }
                        let full = format!("{}{}", h, p);
                        if !alive_pairs.contains(&full) {
                            block.insert(full);
                        }
                    }
                }
            }
        }
    }
    let block_vec: Vec<String> = block.into_iter().collect();

    // 4) 生成存活版 js
    let _ = fs::create_dir_all("dist");
    let _ = fs::create_dir_all("docs");
    let script_text = fs::read_to_string(&up.script_path).unwrap_or_default();
    let tpl = fs::read_to_string("assets/molan-kit-header.js").unwrap_or_default();
    let header = tpl.replace("__BLOCK_URLS__", &serde_json::to_string(&block_vec).unwrap_or_else(|_| "[]".into()));
    let alive_js = format!("{}\n{}", header, script_text);
    let alive_name = format!("墨澜_v{}_存活版.js", up.version);
    let alive_path = format!("dist/{}", alive_name);
    if let Err(e) = fs::write(&alive_path, &alive_js) {
        eprintln!("写 {} 失败: {}", alive_path, e);
    }

    // 校验生成的 js 能不能被 LX 加载
    let verified = match harness(&harness_path, &alive_path, &cfg, "", "", None, &[], None, true) {
        Ok(v) => v["ok"].as_bool().unwrap_or(false),
        Err(e) => {
            eprintln!("存活版校验失败: {}", e);
            false
        }
    };
    println!("存活版: dist/{}  校验={}", alive_name, verified);

    // 5) 写 docs/status.json
    let ts = now_cn();
    let total: usize = res.iter().map(|p| p.backends.len()).sum();
    let alive: usize = res
        .iter()
        .map(|p| p.backends.iter().filter(|b| b.status == "alive").count())
        .sum();
    let plat_json: Vec<Value> = res
        .iter()
        .map(|p| {
            json!({
                "key": p.key,
                "name": p.name,
                "testSong": p.test_song,
                "status": p.status,
                "alive": p.backends.iter().filter(|b| b.status == "alive").count(),
                "total": p.backends.len(),
                "backends": p.backends.iter().map(|b| json!({
                    "name": b.name,
                    "hosts": b.hosts,
                    "paths": b.paths,
                    "status": b.status,
                    "ms": b.ms,
                    "error": b.error,
                    "note": b.note,
                })).collect::<Vec<_>>()
            })
        })
        .collect();
    let status = json!({
        "generatedAt": ts,
        "upstream": {
            "repo": cfg.upstream.repo,
            "version": up.version,
            "file": up.file,
            "commit": up.commit,
            "sha256": up.sha256,
        },
        "summary": { "alive": alive, "total": total, "platforms": res.len() },
        "platforms": plat_json,
        "blockUrls": block_vec,
        "generated": { "file": format!("dist/{}", alive_name), "verified": verified },
    });
    if let Err(e) = fs::write("docs/status.json", serde_json::to_string_pretty(&status).unwrap_or_default()) {
        eprintln!("写 docs/status.json 失败: {}", e);
    }

    // 6) 写 README 状态段
    let table = render_table(&res, &up, &ts);
    let readme = fs::read_to_string("README.md").unwrap_or_default();
    let new_readme = replace_section(&readme, &table);
    if let Err(e) = fs::write("README.md", new_readme) {
        eprintln!("写 README.md 失败: {}", e);
    }

    // 7) 终端小结
    println!("完成：存活 {}/{} 个后端，屏蔽 {} 条，报告 docs/status.json", alive, total, block_vec.len());
    for p in &res {
        let a = p.backends.iter().filter(|b| b.status == "alive").count();
        println!("  {:<14} {}/{}", format!("{} ({})", p.name, p.key), a, p.backends.len());
    }
    let _ = std::io::stdout().flush();
}
