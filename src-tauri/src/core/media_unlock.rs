use crate::config::Config;
use crate::core::handle;
use chrono::Local;
use reqwest::{header::USER_AGENT, Client, Proxy, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;

pub const UNLOCK_PROGRESS_EVENT: &str = "verge://unlock-check-progress";
pub const CHINA_CHECK_PROGRESS_EVENT: &str = "verge://china-check-progress";
pub const IP_VERSION_PROGRESS_EVENT: &str = "verge://ip-version-progress";

const MAX_CONCURRENT_CHECKS: usize = 4;
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
const NETFLIX_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/122.0.0.0 Safari/537.36";
const BAHAMUT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/122.0.0.0 Safari/537.36";

const GEMINI_NAME: &str = "Gemini";
const GEMINI_BLOCKED_CODES: [&str; 9] = ["CHN", "RUS", "BLR", "CUB", "IRN", "PRK", "SYR", "HKG", "MAC"];
const GEMINI_REGION_MARKER: &str = ",2,1,200,\"";

const BILIBILI_CHINA_MAINLAND_NAME: &str = "哔哩哔哩大陆";
const BILIBILI_CHINA_MAINLAND_URL: &str = "https://api.bilibili.com/pgc/player/web/playurl?avid=82846771&qn=0&type=&otype=json&ep_id=307247&fourk=1&fnver=0&fnval=16&module=bangumi";

const BILIBILI_HK_MC_TW_NAME: &str = "哔哩哔哩港澳台";
const BILIBILI_HK_MC_TW_URL: &str = "https://api.bilibili.com/pgc/player/web/playurl?avid=18281381&cid=29892777&qn=0&type=&otype=json&ep_id=183799&fourk=1&fnver=0&fnval=16&module=bangumi";

const CHATGPT_WEB_NAME: &str = "ChatGPT Web";
const CLAUDE_NAME: &str = "Claude";
const CLAUDE_BLOCKED_CODES: &[&str] = &["AF", "BY", "CN", "CU", "HK", "IR", "KP", "MO", "RU", "SY"];

const DISNEY_NAME: &str = "Disney+";
const DISNEY_AUTH_HEADER: &str = "Bearer ZGlzbmV5JmJyb3dzZXImMS4wLjA.Cu56AgSfBTDag5NiRA81oLHkDZfu5L3CKadnefEAY84";
const DISNEY_DEVICE_URL: &str = "https://disney.api.edge.bamgrid.com/devices";
const DISNEY_TOKEN_URL: &str = "https://disney.api.edge.bamgrid.com/token";
const DISNEY_GRAPHQL_URL: &str = "https://disney.api.edge.bamgrid.com/graph/v1/device/graphql";

const MUSE_AI_NAME: &str = "Muse AI";
const MUSE_URL: &str = "https://muse.ai";
const AYMH_ERROR_MARKERS: &[&str] = &[
    "Sorry, something went wrong",
    "static.facebook.com/images/logos",
];

const NETFLIX_NAME: &str = "Netflix";
const PRIME_VIDEO_NAME: &str = "Prime Video";
const SPOTIFY_NAME: &str = "Spotify";
const TIKTOK_NAME: &str = "TikTok";
const YOUTUBE_PREMIUM_NAME: &str = "YouTube Premium";
const BAHAMUT_ANIME_NAME: &str = "Bahamut Anime";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnlockItem {
    pub name: String,
    pub status: String,
    pub region: Option<String>,
    pub check_time: Option<String>,
}

impl UnlockItem {
    pub fn checked(name: &str, status: impl Into<String>, region: Option<String>) -> Self {
        Self {
            name: name.to_string(),
            status: status.into(),
            region,
            check_time: Some(get_local_date_string()),
        }
    }

    pub fn checked_region(name: &str, status: impl Into<String>, country_code: &str) -> Self {
        Self::checked(name, status, Some(Self::region_label(country_code)))
    }

    pub fn region_label(country_code: &str) -> String {
        let code = country_code.trim().to_ascii_uppercase();
        let emoji = country_code_to_emoji(&code);
        format!("{emoji}{code}")
    }

    pub fn pending(name: &str) -> Self {
        Self {
            name: name.to_string(),
            status: "Pending".to_string(),
            region: None,
            check_time: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpChinaCheckResult {
    /// "clean" | "china" | "hk_mo" | "unsupported" | "suspected" | "failed"
    pub verdict: String,
    pub summary: String,
    pub exit_ip: Option<String>,
    pub exit_loc: Option<String>,
    pub gemini_status: String,
    pub gemini_region: Option<String>,
    pub gemini_code: Option<String>,
    pub youtube_region: Option<String>,
    pub youtube_code: Option<String>,
    pub check_time: String,
    pub gemini_item: UnlockItem,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeIpVersion {
    pub group: String,
    pub name: String,
    /// "ipv4" | "ipv6" | "unknown"
    pub version: String,
    pub ip: Option<String>,
}

const IP_PROBE_CONCURRENCY: usize = 12;
const IP_PROBE_TIMEOUT: Duration = Duration::from_secs(3);

async fn probe_single_node_ip_version(
    group: String,
    name: String,
    proxy_val: serde_yaml::Value,
) -> NodeIpVersion {
    let mapping = match proxy_val.as_mapping() {
        Some(m) => m,
        None => {
            return NodeIpVersion {
                group,
                name,
                version: "unknown".to_string(),
                ip: None,
            }
        }
    };

    let server = mapping
        .get(&serde_yaml::Value::from("server"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let port = mapping
        .get(&serde_yaml::Value::from("port"))
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
        })
        .unwrap_or(0) as u16;
    let ip_version_pref = mapping
        .get(&serde_yaml::Value::from("ip-version"))
        .and_then(|v| v.as_str())
        .unwrap_or("dual")
        .to_ascii_lowercase();

    if server.is_empty() || port == 0 {
        return NodeIpVersion {
            group,
            name,
            version: "unknown".to_string(),
            ip: None,
        };
    }

    // 如果本身就是 IP 字面量，直接判断
    if let Ok(ip) = server.parse::<std::net::IpAddr>() {
        let ver = if ip.is_ipv6() { "ipv6" } else { "ipv4" };
        return NodeIpVersion {
            group,
            name,
            version: ver.to_string(),
            ip: Some(ip.to_string()),
        };
    }

    // 解析域名的 IPv4 / IPv6 地址
    let resolved = tokio::time::timeout(
        IP_PROBE_TIMEOUT,
        tokio::net::lookup_host((server.as_str(), port)),
    )
    .await;

    let mut v4_addr: Option<std::net::SocketAddr> = None;
    let mut v6_addr: Option<std::net::SocketAddr> = None;

    if let Ok(Ok(addrs)) = resolved {
        for addr in addrs {
            if addr.is_ipv4() && v4_addr.is_none() {
                v4_addr = Some(addr);
            } else if addr.is_ipv6() && v6_addr.is_none() {
                v6_addr = Some(addr);
            }
            if v4_addr.is_some() && v6_addr.is_some() {
                break;
            }
        }
    }

    // 遵守节点 ip-version 限制
    if ip_version_pref == "ipv4" {
        v6_addr = None;
    } else if ip_version_pref == "ipv6" {
        v4_addr = None;
    }

    let connect_result: Option<std::net::SocketAddr> = match (v4_addr, v6_addr) {
        (Some(a4), Some(a6)) => {
            if ip_version_pref == "ipv4-prefer" {
                if tokio::time::timeout(IP_PROBE_TIMEOUT, tokio::net::TcpStream::connect(a4))
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .is_some()
                {
                    Some(a4)
                } else if tokio::time::timeout(IP_PROBE_TIMEOUT, tokio::net::TcpStream::connect(a6))
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .is_some()
                {
                    Some(a6)
                } else {
                    None
                }
            } else if ip_version_pref == "ipv6-prefer" {
                if tokio::time::timeout(IP_PROBE_TIMEOUT, tokio::net::TcpStream::connect(a6))
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .is_some()
                {
                    Some(a6)
                } else if tokio::time::timeout(IP_PROBE_TIMEOUT, tokio::net::TcpStream::connect(a4))
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .is_some()
                {
                    Some(a4)
                } else {
                    None
                }
            } else {
                // 双栈竞速（模拟 Happy Eyeballs）
                tokio::select! {
                    r4 = tokio::time::timeout(IP_PROBE_TIMEOUT, tokio::net::TcpStream::connect(a4)) => {
                        if r4.ok().and_then(Result::ok).is_some() {
                            Some(a4)
                        } else if tokio::time::timeout(IP_PROBE_TIMEOUT, tokio::net::TcpStream::connect(a6))
                            .await
                            .ok()
                            .and_then(Result::ok)
                            .is_some()
                        {
                            Some(a6)
                        } else {
                            None
                        }
                    }
                    r6 = tokio::time::timeout(IP_PROBE_TIMEOUT, tokio::net::TcpStream::connect(a6)) => {
                        if r6.ok().and_then(Result::ok).is_some() {
                            Some(a6)
                        } else if tokio::time::timeout(IP_PROBE_TIMEOUT, tokio::net::TcpStream::connect(a4))
                            .await
                            .ok()
                            .and_then(Result::ok)
                            .is_some()
                        {
                            Some(a4)
                        } else {
                            None
                        }
                    }
                }
            }
        }
        (Some(a4), None) => tokio::time::timeout(IP_PROBE_TIMEOUT, tokio::net::TcpStream::connect(a4))
            .await
            .ok()
            .and_then(Result::ok)
            .map(|_| a4),
        (None, Some(a6)) => tokio::time::timeout(IP_PROBE_TIMEOUT, tokio::net::TcpStream::connect(a6))
            .await
            .ok()
            .and_then(Result::ok)
            .map(|_| a6),
        (None, None) => None,
    };

    match connect_result {
        Some(addr) => NodeIpVersion {
            group,
            name,
            version: if addr.is_ipv6() {
                "ipv6".to_string()
            } else {
                "ipv4".to_string()
            },
            ip: Some(addr.ip().to_string()),
        },
        None => NodeIpVersion {
            group,
            name,
            version: "unknown".to_string(),
            ip: None,
        },
    }
}

pub async fn check_group_ip_versions(
    group_name: String,
    proxy_names: Vec<String>,
) -> Result<Vec<NodeIpVersion>, String> {
    let all_proxies = collect_runtime_proxies();
    let mut targets = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for name in proxy_names {
        if matches!(
            name.as_str(),
            "DIRECT" | "REJECT" | "REJECT-DROP" | "PASS" | "COMPATIBLE"
        ) {
            continue;
        }
        if !seen.insert(name.clone()) {
            continue;
        }
        if let Some(val) = all_proxies.get(&name) {
            targets.push((name, val.clone()));
        }
    }

    let semaphore = Arc::new(Semaphore::new(IP_PROBE_CONCURRENCY));
    let mut handles = Vec::with_capacity(targets.len());

    for (node_name, val) in targets {
        let group = group_name.clone();
        let semaphore = Arc::clone(&semaphore);
        handles.push(tokio::spawn(async move {
            let _permit = semaphore.acquire().await.ok();
            let item = probe_single_node_ip_version(group, node_name, val).await;
            if let Some(window) = handle::Handle::global().get_window() {
                let _ = window.emit(IP_VERSION_PROGRESS_EVENT, &item);
            }
            item
        }));
    }

    let mut results = Vec::with_capacity(handles.len());
    for h in handles {
        if let Ok(item) = h.await {
            results.push(item);
        }
    }

    Ok(results)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeChinaStatus {
    pub group: String,
    pub name: String,
    pub is_china: bool,
    pub gemini_code: Option<String>,
    /// "china" | "clean" | "other" | "failed"
    pub status: String,
}

struct ProbeGuard {
    child: Option<std::process::Child>,
    dir: std::path::PathBuf,
}

impl Drop for ProbeGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const CHINA_CHECK_CONCURRENCY: usize = 6;
const CHINA_NODE_TIMEOUT: Duration = Duration::from_secs(10);

fn find_mihomo_exe() -> Result<std::path::PathBuf, String> {
    let exe = tauri::utils::platform::current_exe()
        .map_err(|e| format!("无法获取当前程序路径: {e}"))?;
    let dir = exe
        .parent()
        .ok_or_else(|| "无法获取当前程序目录".to_string())?;

    let clash_core = Config::verge()
        .latest()
        .clash_core
        .clone()
        .unwrap_or_else(|| "verge-mihomo".to_string());

    #[cfg(windows)]
    let candidates = [
        format!("{clash_core}.exe"),
        "verge-mihomo.exe".to_string(),
        "verge-mihomo-alpha.exe".to_string(),
    ];
    #[cfg(not(windows))]
    let candidates = [
        clash_core,
        "verge-mihomo".to_string(),
        "verge-mihomo-alpha".to_string(),
    ];

    for name in candidates.iter() {
        let p = dir.join(name);
        if p.exists() {
            return Ok(p);
        }
    }

    Err("未找到 verge-mihomo 内核文件".to_string())
}

fn collect_runtime_proxies() -> std::collections::HashMap<String, serde_yaml::Value> {
    use std::collections::HashMap;
    let mut map = HashMap::new();

    let runtime = Config::runtime();
    let runtime = runtime.latest();
    let Some(cfg) = runtime.config.as_ref() else {
        return map;
    };

    if let Some(seq) = cfg
        .get(&serde_yaml::Value::from("proxies"))
        .and_then(|v| v.as_sequence())
    {
        for item in seq {
            if let Some(name) = item
                .as_mapping()
                .and_then(|m| m.get(&serde_yaml::Value::from("name")))
                .and_then(|v| v.as_str())
            {
                map.insert(name.to_string(), item.clone());
            }
        }
    }

    // 兼容 proxy-providers 缓存文件中的节点
    if let (Ok(home_dir), Some(providers)) = (
        crate::utils::dirs::app_home_dir(),
        cfg.get(&serde_yaml::Value::from("proxy-providers"))
            .and_then(|v| v.as_mapping()),
    ) {
        for (_pname, pval) in providers {
            let Some(path_str) = pval
                .as_mapping()
                .and_then(|m| m.get(&serde_yaml::Value::from("path")))
                .and_then(|v| v.as_str())
            else {
                continue;
            };
            let raw_path = std::path::PathBuf::from(path_str);
            let full_path = if raw_path.is_absolute() {
                raw_path
            } else {
                home_dir.join(raw_path)
            };
            if !full_path.exists() {
                continue;
            }
            if let Ok(content) = std::fs::read_to_string(&full_path) {
                if let Ok(doc) = serde_yaml::from_str::<serde_yaml::Value>(&content) {
                    if let Some(seq) = doc
                        .as_mapping()
                        .and_then(|m| m.get(&serde_yaml::Value::from("proxies")))
                        .and_then(|v| v.as_sequence())
                    {
                        for item in seq {
                            if let Some(name) = item
                                .as_mapping()
                                .and_then(|m| m.get(&serde_yaml::Value::from("name")))
                                .and_then(|v| v.as_str())
                            {
                                map.entry(name.to_string()).or_insert_with(|| item.clone());
                            }
                        }
                    }
                }
            }
        }
    }

    map
}

fn create_proxy_client(port: u16) -> Result<Client, String> {
    let proxy = Proxy::all(format!("http://127.0.0.1:{port}"))
        .map_err(|e| format!("创建节点代理失败: {e}"))?;
    Client::builder()
        .use_rustls_tls()
        .http1_only()
        .no_proxy()
        .proxy(proxy)
        .user_agent(DEFAULT_USER_AGENT)
        .danger_accept_invalid_certs(true)
        .timeout(CHINA_NODE_TIMEOUT)
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {e}"))
}

pub async fn check_group_china_status(
    group_name: String,
    proxy_names: Vec<String>,
) -> Result<Vec<NodeChinaStatus>, String> {
    let mihomo_exe = find_mihomo_exe()?;
    let all_proxies = collect_runtime_proxies();

    let mut targets: Vec<(String, serde_yaml::Value)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for name in proxy_names {
        if matches!(
            name.as_str(),
            "DIRECT" | "REJECT" | "REJECT-DROP" | "PASS" | "COMPATIBLE"
        ) {
            continue;
        }
        if !seen.insert(name.clone()) {
            continue;
        }
        if let Some(val) = all_proxies.get(&name) {
            targets.push((name, val.clone()));
        }
    }

    if targets.is_empty() {
        return Err("当前代理组未找到可检测的实体节点".to_string());
    }

    // 分配临时空闲端口（先全部绑定再统一释放）
    let mut bound = Vec::with_capacity(targets.len());
    let mut ports = Vec::with_capacity(targets.len());
    for _ in 0..targets.len() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("分配临时端口失败: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("读取临时端口失败: {e}"))?
            .port();
        ports.push(port);
        bound.push(listener);
    }
    drop(bound);

    // 生成临时配置文件
    let temp_dir = std::env::temp_dir().join(format!(
        "clash_verge_china_probe_{}_{}",
        std::process::id(),
        chrono::Local::now().timestamp_millis()
    ));
    std::fs::create_dir_all(&temp_dir).map_err(|e| format!("创建临时目录失败: {e}"))?;
    let config_path = temp_dir.join("probe.yaml");

    let mut cfg = serde_yaml::Mapping::new();
    cfg.insert("mode".into(), "rule".into());
    cfg.insert("log-level".into(), "silent".into());
    cfg.insert("ipv6".into(), false.into());
    cfg.insert("allow-lan".into(), false.into());
    cfg.insert("mixed-port".into(), 0.into());

    let mut dns = serde_yaml::Mapping::new();
    dns.insert("enable".into(), true.into());
    dns.insert("enhanced-mode".into(), "normal".into());
    dns.insert(
        "nameserver".into(),
        serde_yaml::Value::Sequence(vec!["223.5.5.5".into(), "119.29.29.29".into()]),
    );
    cfg.insert("dns".into(), serde_yaml::Value::Mapping(dns));

    let proxy_seq: Vec<serde_yaml::Value> = targets.iter().map(|(_, v)| v.clone()).collect();
    cfg.insert("proxies".into(), serde_yaml::Value::Sequence(proxy_seq));

    let mut listener_seq = Vec::with_capacity(targets.len());
    let mut node_ports: Vec<(String, u16)> = Vec::with_capacity(targets.len());
    for (idx, ((name, _), port)) in targets.iter().zip(ports.iter()).enumerate() {
        let mut l = serde_yaml::Mapping::new();
        l.insert("name".into(), format!("probe-{idx}").into());
        l.insert("type".into(), "mixed".into());
        l.insert("listen".into(), "127.0.0.1".into());
        l.insert("port".into(), (*port as u64).into());
        l.insert("proxy".into(), name.as_str().into());
        listener_seq.push(serde_yaml::Value::Mapping(l));
        node_ports.push((name.clone(), *port));
    }
    cfg.insert("listeners".into(), serde_yaml::Value::Sequence(listener_seq));

    let yaml_text =
        serde_yaml::to_string(&cfg).map_err(|e| format!("序列化探测配置失败: {e}"))?;
    std::fs::write(&config_path, yaml_text).map_err(|e| format!("写入探测配置失败: {e}"))?;

    // 启动临时 mihomo（Windows 下无控制台窗口）
    let mut cmd = std::process::Command::new(&mihomo_exe);
    cmd.args([
        "-d",
        &temp_dir.to_string_lossy(),
        "-f",
        &config_path.to_string_lossy(),
    ])
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }

    let child = cmd
        .spawn()
        .map_err(|e| format!("启动临时探测内核失败: {e}"))?;

    let mut guard = ProbeGuard {
        child: Some(child),
        dir: temp_dir,
    };

    // 等待首个端口就绪（最长 5s）
    let first_port = node_ports[0].1;
    let mut ready = false;
    for _ in 0..50 {
        if let Some(c) = guard.child.as_mut() {
            if let Ok(Some(status)) = c.try_wait() {
                return Err(format!("临时探测内核异常退出: {status}"));
            }
        }
        if tokio::net::TcpStream::connect(("127.0.0.1", first_port))
            .await
            .is_ok()
        {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    if !ready {
        return Err("临时探测内核启动超时".to_string());
    }

    // 并发检测每个节点
    let semaphore = Arc::new(Semaphore::new(CHINA_CHECK_CONCURRENCY));
    let mut handles = Vec::with_capacity(node_ports.len());

    for (node_name, port) in node_ports {
        let group = group_name.clone();
        let semaphore = Arc::clone(&semaphore);
        handles.push(tokio::spawn(async move {
            let _permit = semaphore.acquire().await.ok();
            let item = match create_proxy_client(port) {
                Ok(client) => {
                    let (_g_status, g_code) =
                        tokio::time::timeout(CHINA_NODE_TIMEOUT, fetch_gemini_detail(&client))
                            .await
                            .unwrap_or(("Failed", None));
                    match g_code.as_deref() {
                        Some("CHN") => NodeChinaStatus {
                            group,
                            name: node_name,
                            is_china: true,
                            gemini_code: g_code,
                            status: "china".to_string(),
                        },
                        Some(code) if GEMINI_BLOCKED_CODES.contains(&code) => NodeChinaStatus {
                            group,
                            name: node_name,
                            is_china: false,
                            gemini_code: g_code,
                            status: "other".to_string(),
                        },
                        Some(_) => NodeChinaStatus {
                            group,
                            name: node_name,
                            is_china: false,
                            gemini_code: g_code,
                            status: "clean".to_string(),
                        },
                        None => NodeChinaStatus {
                            group,
                            name: node_name,
                            is_china: false,
                            gemini_code: None,
                            status: "failed".to_string(),
                        },
                    }
                }
                Err(_) => NodeChinaStatus {
                    group,
                    name: node_name,
                    is_china: false,
                    gemini_code: None,
                    status: "failed".to_string(),
                },
            };

            if let Some(window) = handle::Handle::global().get_window() {
                let _ = window.emit(CHINA_CHECK_PROGRESS_EVENT, &item);
            }
            item
        }));
    }

    let mut results = Vec::with_capacity(handles.len());
    for h in handles {
        if let Ok(item) = h.await {
            results.push(item);
        }
    }

    // guard 在这里 drop，自动 kill 临时内核并清理临时目录
    drop(guard);
    Ok(results)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UnlockCheck {
    BilibiliChinaMainland,
    BilibiliHkMcTw,
    ChatGptWeb,
    Claude,
    Gemini,
    MuseAi,
    YouTubePremium,
    BahamutAnime,
    Netflix,
    DisneyPlus,
    PrimeVideo,
    Spotify,
    TikTok,
}

impl UnlockCheck {
    const ALL: &'static [Self] = &[
        Self::BilibiliChinaMainland,
        Self::BilibiliHkMcTw,
        Self::ChatGptWeb,
        Self::Claude,
        Self::Gemini,
        Self::MuseAi,
        Self::YouTubePremium,
        Self::BahamutAnime,
        Self::Netflix,
        Self::DisneyPlus,
        Self::PrimeVideo,
        Self::Spotify,
        Self::TikTok,
    ];

    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|check| check.name() == name)
    }

    const fn name(self) -> &'static str {
        match self {
            Self::BilibiliChinaMainland => BILIBILI_CHINA_MAINLAND_NAME,
            Self::BilibiliHkMcTw => BILIBILI_HK_MC_TW_NAME,
            Self::ChatGptWeb => CHATGPT_WEB_NAME,
            Self::Claude => CLAUDE_NAME,
            Self::Gemini => GEMINI_NAME,
            Self::MuseAi => MUSE_AI_NAME,
            Self::YouTubePremium => YOUTUBE_PREMIUM_NAME,
            Self::BahamutAnime => BAHAMUT_ANIME_NAME,
            Self::Netflix => NETFLIX_NAME,
            Self::DisneyPlus => DISNEY_NAME,
            Self::PrimeVideo => PRIME_VIDEO_NAME,
            Self::Spotify => SPOTIFY_NAME,
            Self::TikTok => TIKTOK_NAME,
        }
    }

    async fn check(self, client: &Client) -> UnlockItem {
        match self {
            Self::BilibiliChinaMainland => {
                check_bilibili(client, BILIBILI_CHINA_MAINLAND_NAME, BILIBILI_CHINA_MAINLAND_URL)
                    .await
            }
            Self::BilibiliHkMcTw => {
                check_bilibili(client, BILIBILI_HK_MC_TW_NAME, BILIBILI_HK_MC_TW_URL).await
            }
            Self::ChatGptWeb => check_chatgpt(client).await,
            Self::Claude => check_claude(client).await,
            Self::Gemini => check_gemini(client).await,
            Self::MuseAi => check_muse_ai(client).await,
            Self::YouTubePremium => check_youtube_premium(client).await,
            Self::BahamutAnime => check_bahamut_anime(client).await,
            Self::Netflix => check_netflix(client).await,
            Self::DisneyPlus => check_disney_plus(client).await,
            Self::PrimeVideo => check_prime_video(client).await,
            Self::Spotify => check_spotify(client).await,
            Self::TikTok => check_tiktok(client).await,
        }
    }

    async fn check_with_timeout(self, client: &Client) -> UnlockItem {
        tokio::time::timeout(CHECK_TIMEOUT, self.check(client))
            .await
            .unwrap_or_else(|_| UnlockItem::checked(self.name(), "Failed", None))
    }
}

pub fn default_unlock_items() -> Vec<UnlockItem> {
    UnlockCheck::ALL
        .iter()
        .map(|check| UnlockItem::pending(check.name()))
        .collect()
}

fn create_client() -> Result<Client, String> {
    let mut builder = Client::builder()
        .use_rustls_tls()
        .http1_only()
        .no_proxy()
        .user_agent(DEFAULT_USER_AGENT)
        .danger_accept_invalid_certs(true)
        .tcp_keepalive(Duration::from_secs(60))
        .timeout(CHECK_TIMEOUT);

    let port = Config::verge()
        .latest()
        .verge_mixed_port
        .unwrap_or(Config::clash().data().get_mixed_port());
    let tun_mode = Config::verge().latest().enable_tun_mode.unwrap_or(false);

    if !tun_mode {
        let proxy_url = format!("http://127.0.0.1:{port}");
        let proxy = Proxy::all(&proxy_url).map_err(|e| format!("创建代理失败: {e}"))?;
        builder = builder.proxy(proxy);
    }

    builder
        .build()
        .map_err(|e| format!("创建HTTP客户端失败: {e}"))
}

pub async fn check_media_unlock() -> Result<Vec<UnlockItem>, String> {
    let client = create_client()?;
    let semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_CHECKS));
    let mut handles = Vec::with_capacity(UnlockCheck::ALL.len());

    for check in UnlockCheck::ALL.iter().copied() {
        let client = client.clone();
        let semaphore = Arc::clone(&semaphore);
        handles.push(tokio::spawn(async move {
            let _permit = semaphore.acquire().await.ok();
            let item = check.check_with_timeout(&client).await;
            if let Some(window) = handle::Handle::global().get_window() {
                let _ = window.emit(UNLOCK_PROGRESS_EVENT, &item);
            }
            item
        }));
    }

    let mut results = Vec::with_capacity(handles.len());
    for task in handles {
        match task.await {
            Ok(item) => results.push(item),
            Err(e) => log::error!(target: "app", "media unlock task failed: {e}"),
        }
    }

    Ok(results)
}

pub async fn check_media_unlock_item(name: String) -> Result<UnlockItem, String> {
    let check =
        UnlockCheck::from_name(&name).ok_or_else(|| format!("未知的流媒体检测项目: {name}"))?;
    let client = create_client()?;
    Ok(check.check_with_timeout(&client).await)
}

pub async fn check_ip_china_status() -> Result<IpChinaCheckResult, String> {
    let client = create_client()?;
    let (gemini_raw, trace_raw, youtube_raw) = tokio::join!(
        tokio::time::timeout(CHECK_TIMEOUT, fetch_gemini_detail(&client)),
        tokio::time::timeout(CHECK_TIMEOUT, fetch_cf_trace(&client)),
        tokio::time::timeout(CHECK_TIMEOUT, fetch_youtube_code(&client)),
    );

    let (gemini_status, gemini_code) = gemini_raw.unwrap_or(("Failed", None));
    let (exit_ip, exit_loc) = trace_raw.unwrap_or((None, None));
    let youtube_code = youtube_raw.unwrap_or(None);

    let gemini_region = gemini_code
        .as_deref()
        .map(UnlockItem::region_label);
    let youtube_region = youtube_code
        .as_deref()
        .map(UnlockItem::region_label);

    let gemini_item = match gemini_code.as_deref() {
        Some(code) => UnlockItem::checked_region(GEMINI_NAME, gemini_status, code),
        None => UnlockItem::checked(GEMINI_NAME, gemini_status, None),
    };

    let norm_gemini = gemini_code.as_deref().map(normalize_alpha2);
    let norm_exit = exit_loc.as_deref().map(|c| c.to_ascii_uppercase());
    let norm_yt = youtube_code.as_deref().map(normalize_alpha2);

    let (verdict, summary) = classify_china_verdict(
        gemini_code.as_deref(),
        norm_gemini.as_deref(),
        norm_exit.as_deref(),
        norm_yt.as_deref(),
    );

    Ok(IpChinaCheckResult {
        verdict: verdict.to_string(),
        summary,
        exit_ip,
        exit_loc: norm_exit.as_deref().map(UnlockItem::region_label),
        gemini_status: gemini_status.to_string(),
        gemini_region,
        gemini_code,
        youtube_region,
        youtube_code,
        check_time: get_local_date_string(),
        gemini_item,
    })
}

fn classify_china_verdict(
    gemini_code: Option<&str>,
    gemini_alpha2: Option<&str>,
    exit_alpha2: Option<&str>,
    yt_alpha2: Option<&str>,
) -> (&'static str, String) {
    // 1. Gemini 明确返回 CN
    if matches!(gemini_code, Some("CHN")) || matches!(gemini_alpha2, Some("CN")) {
        if let Some(loc) = exit_alpha2 {
            if loc != "CN" {
                return (
                    "suspected",
                    format!("疑似送中！出口 IP 属地 {loc}，但 Gemini 识别为 CHN（中国大陆）"),
                );
            }
        }
        return ("china", "已送中 (CHN) — Gemini 不可用".to_string());
    }

    // 2. Gemini 返回香港 / 澳门
    if matches!(gemini_code, Some("HKG") | Some("MAC")) {
        let code = gemini_code.unwrap_or("HKG");
        if let Some(loc) = exit_alpha2 {
            if loc != "HK" && loc != "MO" {
                return (
                    "suspected",
                    format!("地区异常/疑似送中！出口 IP 属地 {loc}，但 Gemini 识别为 {code}"),
                );
            }
        }
        return ("hk_mo", format!("受限地区 ({code}) — Gemini 不支持港澳地区"));
    }

    // 3. Gemini 返回其他不支持地区
    if let Some(code) = gemini_code {
        if GEMINI_BLOCKED_CODES.contains(&code) {
            return ("unsupported", format!("地区不支持 ({code}) — Gemini 不可用"));
        }
        // Gemini 正常，但 YouTube 识别为 CN（辅助预警）
        if matches!(yt_alpha2, Some("CN")) {
            return (
                "suspected",
                format!("疑似部分送中：Gemini 正常 ({code})，但 YouTube 识别为 CN"),
            );
        }
        return ("clean", format!("未送中，Gemini 可用 ({code})"));
    }

    // 4. Gemini 请求失败时，退化使用 YouTube + Cloudflare 属地判断
    if matches!(yt_alpha2, Some("CN")) {
        return (
            "suspected",
            "Gemini 检测失败，但 YouTube 识别为 CN，疑似送中".to_string(),
        );
    }
    if matches!(exit_alpha2, Some("CN")) {
        return (
            "china",
            "Gemini 检测失败，出口 IP 属地为 CN（中国大陆）".to_string(),
        );
    }
    if let Some(loc) = exit_alpha2 {
        return (
            "failed",
            format!("Gemini 页面解析失败（当前出口 IP 属地 {loc}），请重试"),
        );
    }

    ("failed", "检测失败，请检查代理连接或节点是否可用".to_string())
}

async fn fetch_gemini_detail(client: &Client) -> (&'static str, Option<String>) {
    let Ok(response) = client.get("https://gemini.google.com").send().await else {
        return ("Failed", None);
    };

    let Ok(body) = response.text().await else {
        return ("Failed", None);
    };

    let Some(code) = body
        .split_once(GEMINI_REGION_MARKER)
        .and_then(|(_, rest)| rest.get(..3))
        .filter(|code| code.bytes().all(|c| c.is_ascii_uppercase()))
    else {
        return ("Failed", None);
    };

    let status = if GEMINI_BLOCKED_CODES.contains(&code) {
        "No"
    } else {
        "Yes"
    };

    (status, Some(code.to_string()))
}

async fn fetch_cf_trace(client: &Client) -> (Option<String>, Option<String>) {
    let Some(body) = get_text(client, "https://www.cloudflare.com/cdn-cgi/trace").await else {
        return (None, None);
    };

    let mut ip = None;
    let mut loc = None;
    for line in body.lines() {
        if let Some(v) = line.strip_prefix("ip=") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                ip = Some(trimmed.to_string());
            }
        } else if let Some(v) = line.strip_prefix("loc=") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                loc = Some(trimmed.to_ascii_uppercase());
            }
        }
    }
    (ip, loc)
}

async fn fetch_youtube_code(client: &Client) -> Option<String> {
    let body = get_text(client, "https://www.youtube.com/premium?hl=en").await?;
    extract_youtube_region(&body)
}

async fn check_gemini(client: &Client) -> UnlockItem {
    let (status, code) = fetch_gemini_detail(client).await;
    match code {
        Some(c) => UnlockItem::checked_region(GEMINI_NAME, status, &c),
        None => UnlockItem::checked(GEMINI_NAME, status, None),
    }
}

#[derive(Deserialize)]
struct BilibiliResponse {
    code: i64,
}

async fn check_bilibili(client: &Client, name: &str, url: &str) -> UnlockItem {
    let status = match client.get(url).send().await {
        Ok(response) => match response.json::<BilibiliResponse>().await {
            Ok(body) => match body.code {
                0 => "Yes",
                -10403 => "No",
                _ => "Failed",
            },
            Err(_) => "Failed",
        },
        Err(_) => "Failed",
    };

    UnlockItem::checked(name, status, None)
}

#[derive(Deserialize)]
struct BahamutDeviceResponse {
    deviceid: String,
}

async fn check_bahamut_anime(client: &Client) -> UnlockItem {
    let get = |url: &str| client.get(url).header(USER_AGENT, BAHAMUT_USER_AGENT);
    let device = match get("https://ani.gamer.com.tw/ajax/getdeviceid.php")
        .send()
        .await
    {
        Ok(res) => res.json::<BahamutDeviceResponse>().await.ok(),
        Err(_) => None,
    };

    let Some(device) = device else {
        return UnlockItem::checked(BAHAMUT_ANIME_NAME, "Failed", None);
    };

    let token_url = format!(
        "https://ani.gamer.com.tw/ajax/token.php?adID=89422&sn=37783&device={}",
        device.deviceid
    );

    let unlocked = match get(&token_url).send().await {
        Ok(res) => match res.text().await {
            Ok(body) => body.contains("animeSn"),
            Err(_) => false,
        },
        Err(_) => false,
    };

    if !unlocked {
        return UnlockItem::checked(BAHAMUT_ANIME_NAME, "No", None);
    }

    let region = match get("https://ani.gamer.com.tw/").send().await {
        Ok(res) => res.text().await.ok().and_then(|body| {
            body.split_once("data-geo=\"")
                .and_then(|(_, rest)| rest.split_once('"'))
                .map(|(code, _)| UnlockItem::region_label(code))
        }),
        Err(_) => None,
    };

    UnlockItem::checked(BAHAMUT_ANIME_NAME, "Yes", region)
}

async fn check_chatgpt(client: &Client) -> UnlockItem {
    let region = get_trace_location(client, "https://chat.openai.com/cdn-cgi/trace")
        .await
        .map(|loc| UnlockItem::region_label(&loc));

    let web_status = get_text(client, "https://api.openai.com/compliance/cookie_requirements")
        .await
        .map_or("Failed", |body| {
            if body.to_ascii_lowercase().contains("unsupported_country") {
                "Unsupported Country/Region"
            } else {
                "Yes"
            }
        });

    UnlockItem::checked(CHATGPT_WEB_NAME, web_status, region)
}

async fn check_claude(client: &Client) -> UnlockItem {
    let code = get_trace_location(client, "https://claude.ai/cdn-cgi/trace")
        .await
        .map(|c| c.trim().to_ascii_uppercase());

    let Some(code) = code else {
        return UnlockItem::checked(CLAUDE_NAME, "Failed", None);
    };

    let status = if CLAUDE_BLOCKED_CODES.contains(&code.as_str()) {
        "No"
    } else {
        "Yes"
    };

    UnlockItem::checked_region(CLAUDE_NAME, status, &code)
}

#[derive(Deserialize)]
struct DisneyDeviceResponse {
    assertion: String,
}

#[derive(Deserialize)]
struct DisneyTokenResponse {
    refresh_token: String,
}

fn disney_item(status: impl Into<String>, region: Option<String>) -> UnlockItem {
    UnlockItem::checked(DISNEY_NAME, status, region)
}

async fn check_disney_plus(client: &Client) -> UnlockItem {
    let assertion = match disney_get_assertion(client).await {
        Ok(a) => a,
        Err(item) => return item,
    };

    let refresh_token = match disney_get_refresh_token(client, &assertion).await {
        Ok(t) => t,
        Err(item) => return item,
    };

    let unavailable = disney_is_unavailable(client).await;

    let response = match client
        .post(DISNEY_GRAPHQL_URL)
        .header("authorization", DISNEY_AUTH_HEADER)
        .json(&json!({
            "query": "mutation refreshToken($input: RefreshTokenInput!) { refreshToken(refreshToken: $input) { activeSession { sessionId } } }",
            "variables": {
                "input": {
                    "refreshToken": refresh_token
                }
            }
        }))
        .send()
        .await
    {
        Ok(r) => r,
        Err(_) => return disney_item("Failed (Network Connection)", None),
    };

    let status = response.status();
    let body = response.text().await.unwrap_or_default();

    if !status.is_success() || body.is_empty() {
        return disney_fallback_region(client)
            .await
            .unwrap_or_else(|| disney_item(format!("Failed (GraphQL: {status})"), None));
    }

    let Ok(data) = serde_json::from_str::<Value>(&body) else {
        return disney_fallback_region(client)
            .await
            .unwrap_or_else(|| disney_item("Failed (Invalid GraphQL Response)", None));
    };

    let Some(region) = find_json_string(&data, "countryCode") else {
        return disney_fallback_region(client)
            .await
            .unwrap_or_else(|| disney_item("No", None));
    };

    if region == "JP" {
        return UnlockItem::checked_region(DISNEY_NAME, "Yes", region);
    }

    if unavailable {
        return disney_item("No", None);
    }

    match find_json_bool(&data, "inSupportedLocation") {
        Some(true) => UnlockItem::checked_region(DISNEY_NAME, "Yes", region),
        Some(false) => disney_item(
            "Soon",
            Some(format!("{}（即将上线）", UnlockItem::region_label(region))),
        ),
        None => disney_item(format!("Failed (Unknown region status for {region})"), None),
    }
}

async fn disney_get_assertion(client: &Client) -> Result<String, UnlockItem> {
    let response = client
        .post(DISNEY_DEVICE_URL)
        .header("authorization", DISNEY_AUTH_HEADER)
        .json(&json!({
            "deviceFamily": "browser",
            "applicationRuntime": "chrome",
            "deviceProfile": "windows",
            "attributes": {}
        }))
        .send()
        .await
        .map_err(|_| disney_item("Failed (Network Connection)", None))?;

    if response.status() == StatusCode::FORBIDDEN {
        return Err(disney_item("No (IP Banned By Disney+)", None));
    }

    response
        .json::<DisneyDeviceResponse>()
        .await
        .map(|data| data.assertion)
        .map_err(|_| disney_item("Failed (Cannot extract assertion)", None))
}

async fn disney_get_refresh_token(client: &Client, assertion: &str) -> Result<String, UnlockItem> {
    let response = client
        .post(DISNEY_TOKEN_URL)
        .header("authorization", DISNEY_AUTH_HEADER)
        .form(&[
            ("grant_type", "urn:ietf:params:oauth:grant-type:token-exchange"),
            ("latitude", "0"),
            ("longitude", "0"),
            ("platform", "browser"),
            ("subject_token", assertion),
            ("subject_token_type", "urn:bamtech:params:oauth:token-type:device"),
        ])
        .send()
        .await
        .map_err(|_| disney_item("Failed (Network Connection)", None))?;

    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|_| disney_item("Failed (Cannot read token response)", None))?;

    if status == StatusCode::FORBIDDEN
        || body.contains("forbidden-location")
        || body.contains("403 ERROR")
    {
        return Err(disney_item("No (IP Banned By Disney+)", None));
    }

    serde_json::from_str::<DisneyTokenResponse>(&body)
        .map(|data| data.refresh_token)
        .map_err(|_| disney_item(format!("Failed (Cannot extract refresh token: {status})"), None))
}

async fn disney_is_unavailable(client: &Client) -> bool {
    client
        .get("https://disneyplus.com")
        .send()
        .await
        .map_or(true, |response| {
            let url = response.url().as_str();
            url.contains("preview") || url.contains("unavailable")
        })
}

async fn disney_fallback_region(client: &Client) -> Option<UnlockItem> {
    let body = get_text(client, "https://www.disneyplus.com/").await?;
    let region = extract_quoted_field(&body, "region")?;
    Some(disney_item(
        "Yes",
        Some(format!(
            "{} (from main page)",
            UnlockItem::region_label(region)
        )),
    ))
}

async fn check_muse_ai(client: &Client) -> UnlockItem {
    let Ok(response) = client.get(MUSE_URL).send().await else {
        return UnlockItem::checked(MUSE_AI_NAME, "Failed (Network Connection)", None);
    };

    let status = response.status();
    let landed_on_aymh = response.url().host_str() == Some("auth.muse.ai");
    let body = response.text().await.unwrap_or_default();

    let behind_anti_bot =
        landed_on_aymh || AYMH_ERROR_MARKERS.iter().any(|marker| body.contains(marker));

    let result = if behind_anti_bot {
        "Risky"
    } else if status.is_success() {
        "Yes"
    } else {
        classify_restricted_status(status).unwrap_or("Failed")
    };

    UnlockItem::checked(MUSE_AI_NAME, result, None)
}

#[derive(Deserialize)]
struct FastResponse {
    targets: Vec<FastTarget>,
}

#[derive(Deserialize)]
struct FastTarget {
    location: FastLocation,
}

#[derive(Deserialize)]
struct FastLocation {
    country: String,
}

fn netflix_item(status: impl Into<String>) -> UnlockItem {
    UnlockItem::checked(NETFLIX_NAME, status, None)
}

async fn check_netflix(client: &Client) -> UnlockItem {
    let cdn = check_netflix_cdn(client).await;
    if cdn.status == "Yes" || cdn.status.starts_with("No") {
        return cdn;
    }

    let (r1, r2) = tokio::join!(
        check_netflix_title(client, "81280792"),
        check_netflix_title(client, "70143836"),
    );

    let (Ok(status1), Ok(status2)) = (r1, r2) else {
        return netflix_item("Failed");
    };

    if status1 == StatusCode::NOT_FOUND && status2 == StatusCode::NOT_FOUND {
        return netflix_item("Originals Only");
    }

    if status1 == StatusCode::FORBIDDEN || status2 == StatusCode::FORBIDDEN {
        return netflix_item("No");
    }

    if [status1, status2]
        .iter()
        .any(|s| matches!(*s, StatusCode::OK | StatusCode::MOVED_PERMANENTLY))
    {
        return check_netflix_region(client).await;
    }

    netflix_item(format!("Failed (状态码: {status1}_{status2})"))
}

async fn check_netflix_title(client: &Client, id: &str) -> reqwest::Result<StatusCode> {
    client
        .get(format!("https://www.netflix.com/title/{id}"))
        .timeout(NETFLIX_TIMEOUT)
        .send()
        .await
        .map(|res| res.status())
}

async fn check_netflix_region(client: &Client) -> UnlockItem {
    let response = match client
        .get("https://www.netflix.com/title/80018499")
        .timeout(NETFLIX_TIMEOUT)
        .send()
        .await
    {
        Ok(res) => res,
        Err(e) => {
            log::error!(target: "app", "获取 Netflix 区域信息失败: {e}");
            return netflix_item("Yes (但无法获取区域)");
        }
    };

    let region = response
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .and_then(|location| location.split('/').nth(3))
        .and_then(|region| region.split('-').next())
        .filter(|region| !region.is_empty())
        .unwrap_or("us");

    UnlockItem::checked_region(NETFLIX_NAME, "Yes", region)
}

async fn check_netflix_cdn(client: &Client) -> UnlockItem {
    let response = match client
        .get("https://api.fast.com/netflix/speedtest/v2?https=true&token=YXNkZmFzZGxmbnNkYWZoYXNkZmhrYWxm&urlCount=5")
        .timeout(NETFLIX_TIMEOUT)
        .send()
        .await
    {
        Ok(res) => res,
        Err(e) => {
            log::error!(target: "app", "Fast.com API 请求失败: {e}");
            return netflix_item("Failed (CDN API)");
        }
    };

    if response.status() == StatusCode::FORBIDDEN {
        return netflix_item("No (IP Banned By Netflix)");
    }

    match response.json::<FastResponse>().await {
        Ok(data) => data.targets.first().map_or_else(
            || netflix_item("Unknown"),
            |target| UnlockItem::checked_region(NETFLIX_NAME, "Yes", &target.location.country),
        ),
        Err(e) => {
            log::error!(target: "app", "解析 Fast.com API 响应失败: {e}");
            netflix_item("Failed (解析错误)")
        }
    }
}

async fn check_prime_video(client: &Client) -> UnlockItem {
    let response = match client.get("https://www.primevideo.com").send().await {
        Ok(response) => response,
        Err(_) => {
            return UnlockItem::checked(PRIME_VIDEO_NAME, "Failed (Network Connection)", None);
        }
    };

    let body = match response.text().await {
        Ok(body) => body,
        Err(_) => {
            return UnlockItem::checked(PRIME_VIDEO_NAME, "Failed (Cannot Read Response)", None);
        }
    };

    if body.contains("isServiceRestricted") {
        return UnlockItem::checked(PRIME_VIDEO_NAME, "No (Service Not Available)", None);
    }

    let region = body
        .split_once(r#""currentTerritory":""#)
        .and_then(|(_, rest)| rest.split_once('"'))
        .map(|(region, _)| region);

    match region {
        Some(region) => UnlockItem::checked_region(PRIME_VIDEO_NAME, "Yes", region),
        None => UnlockItem::checked(PRIME_VIDEO_NAME, "Failed (PAGE ERROR)", None),
    }
}

async fn check_spotify(client: &Client) -> UnlockItem {
    let response = match client
        .get("https://www.spotify.com/api/content/v1/country-selector?platform=web&format=json")
        .send()
        .await
    {
        Ok(response) => response,
        Err(_) => return UnlockItem::checked(SPOTIFY_NAME, "Failed", None),
    };

    let status = response.status();
    let final_url = response.url().clone();
    let body = response.text().await.unwrap_or_default();

    let region =
        spotify_extract_region(&final_url).or_else(|| spotify_extract_region_from_body(&body));

    let result = if let Some(s) = classify_restricted_status(status) {
        s
    } else if body
        .to_ascii_lowercase()
        .contains("not available in your country")
    {
        "No"
    } else {
        "Yes"
    };

    UnlockItem::checked(SPOTIFY_NAME, result, region)
}

fn spotify_extract_region(url: &Url) -> Option<String> {
    let segment = url.path_segments()?.next()?;
    if segment.is_empty() || segment == "api" {
        return None;
    }
    let code = segment.split('-').next()?.to_ascii_uppercase();
    Some(UnlockItem::region_label(&code))
}

fn spotify_extract_region_from_body(body: &str) -> Option<String> {
    let code = body
        .split_once(r#""countryCode":""#)?
        .1
        .split_once('"')?
        .0
        .to_ascii_uppercase();
    (!code.is_empty()).then(|| UnlockItem::region_label(&code))
}

async fn check_tiktok(client: &Client) -> UnlockItem {
    let (mut status, mut region) =
        check_tiktok_url(client, "https://www.tiktok.com/cdn-cgi/trace").await;

    if region.is_none() || status == "Failed" {
        let (fallback_status, fallback_region) =
            check_tiktok_url(client, "https://www.tiktok.com/").await;
        if status != "No" {
            status = fallback_status;
        }
        region = region.or(fallback_region);
    }

    UnlockItem::checked(TIKTOK_NAME, status, region)
}

async fn check_tiktok_url(client: &Client, url: &str) -> (&'static str, Option<String>) {
    let Ok(response) = client.get(url).send().await else {
        return ("Failed", None);
    };
    let status = response.status();
    let Ok(body) = response.text().await else {
        return ("Failed", None);
    };

    let verdict = if let Some(s) = classify_restricted_status(status) {
        s
    } else {
        let lower = body.to_ascii_lowercase();
        if [
            "access denied",
            "not available in your region",
            "tiktok is not available",
        ]
        .iter()
        .any(|text| lower.contains(text))
        {
            "No"
        } else {
            "Yes"
        }
    };

    let region = extract_quoted_field(&body, "region").and_then(|r| {
        let code = r.split('-').next()?.to_ascii_uppercase();
        (!code.is_empty()).then(|| UnlockItem::region_label(&code))
    });

    (verdict, region)
}

async fn check_youtube_premium(client: &Client) -> UnlockItem {
    let Ok(response) = client
        .get("https://www.youtube.com/premium?hl=en")
        .send()
        .await
    else {
        return UnlockItem::checked(YOUTUBE_PREMIUM_NAME, "Failed", None);
    };

    let status = response.status();
    let Ok(body) = response.text().await else {
        return UnlockItem::checked(YOUTUBE_PREMIUM_NAME, "Failed", None);
    };

    let region = extract_youtube_region(&body).map(|code| UnlockItem::region_label(&code));

    let lower = body.to_ascii_lowercase();
    let result = if [
        "youtube premium is not available in your country",
        "premium is not available in your country",
        "premium is not available in your region",
    ]
    .iter()
    .any(|text| lower.contains(text))
    {
        "No"
    } else if status.is_success()
        && ["youtube premium", "ad-free", r#""browseid":"spunlimited""#]
            .iter()
            .any(|text| lower.contains(text))
    {
        "Yes"
    } else {
        "Failed"
    };

    UnlockItem::checked(YOUTUBE_PREMIUM_NAME, result, region)
}

fn extract_youtube_region(body: &str) -> Option<String> {
    ["GL", "countryCode", "country_code"]
        .iter()
        .find_map(|key| extract_quoted_field(body, key))
        .or_else(|| {
            let rest = body
                .split_once(r#"id="country-code""#)
                .or_else(|| body.split_once("id='country-code'"))?
                .1;
            let value = rest.split_once('>')?.1.split_once('<')?.0.trim();
            (!value.is_empty()).then_some(value)
        })
        .map(str::to_ascii_uppercase)
}

fn get_local_date_string() -> String {
    Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

async fn get_text(client: &Client, url: &str) -> Option<String> {
    client.get(url).send().await.ok()?.text().await.ok()
}

async fn get_trace_location(client: &Client, url: &str) -> Option<String> {
    get_text(client, url)
        .await?
        .lines()
        .find_map(|line| line.strip_prefix("loc="))
        .map(str::to_owned)
}

fn extract_quoted_field<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    let (_, rest) = body.split_once(&format!(r#""{key}""#))?;
    let value = rest.split_once(':')?.1.trim_start();
    let value = value.strip_prefix('"')?;
    Some(value.split_once('"')?.0)
}

fn classify_restricted_status(status: StatusCode) -> Option<&'static str> {
    if matches!(
        status,
        StatusCode::FORBIDDEN | StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS
    ) {
        Some("No")
    } else if !status.is_success() {
        Some("Failed")
    } else {
        None
    }
}

fn find_json_string<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    match value {
        Value::Object(map) => map
            .get(key)
            .and_then(Value::as_str)
            .or_else(|| map.values().find_map(|v| find_json_string(v, key))),
        Value::Array(array) => array.iter().find_map(|v| find_json_string(v, key)),
        _ => None,
    }
}

fn find_json_bool(value: &Value, key: &str) -> Option<bool> {
    match value {
        Value::Object(map) => map
            .get(key)
            .and_then(Value::as_bool)
            .or_else(|| map.values().find_map(|v| find_json_bool(v, key))),
        Value::Array(array) => array.iter().find_map(|v| find_json_bool(v, key)),
        _ => None,
    }
}

fn country_code_to_emoji(country_code: &str) -> String {
    let alpha2 = normalize_alpha2(country_code);
    let bytes = alpha2.as_bytes();
    if bytes.len() != 2 || !bytes.iter().all(|b| b.is_ascii_uppercase()) {
        return String::new();
    }
    let c1 = 0x1F1E6 + (bytes[0] as u32) - ('A' as u32);
    let c2 = 0x1F1E6 + (bytes[1] as u32) - ('A' as u32);
    char::from_u32(c1)
        .and_then(|x| char::from_u32(c2).map(|y| format!("{x}{y}")))
        .unwrap_or_default()
}

fn normalize_alpha2(code: &str) -> String {
    let uc = code.trim().to_ascii_uppercase();
    if uc.len() == 2 {
        return uc;
    }
    if uc.len() != 3 {
        return String::new();
    }
    match uc.as_str() {
        "USA" => "US",
        "CHN" => "CN",
        "HKG" => "HK",
        "MAC" => "MO",
        "TWN" => "TW",
        "JPN" => "JP",
        "KOR" => "KR",
        "SGP" => "SG",
        "GBR" => "GB",
        "DEU" => "DE",
        "FRA" => "FR",
        "NLD" => "NL",
        "CAN" => "CA",
        "AUS" => "AU",
        "NZL" => "NZ",
        "RUS" => "RU",
        "UKR" => "UA",
        "BLR" => "BY",
        "IND" => "IN",
        "IDN" => "ID",
        "MYS" => "MY",
        "THA" => "TH",
        "VNM" => "VN",
        "PHL" => "PH",
        "TUR" => "TR",
        "ARE" => "AE",
        "SAU" => "SA",
        "ISR" => "IL",
        "BRA" => "BR",
        "ARG" => "AR",
        "MEX" => "MX",
        "CHL" => "CL",
        "COL" => "CO",
        "ESP" => "ES",
        "ITA" => "IT",
        "CHE" => "CH",
        "SWE" => "SE",
        "NOR" => "NO",
        "FIN" => "FI",
        "DNK" => "DK",
        "POL" => "PL",
        "CZE" => "CZ",
        "AUT" => "AT",
        "BEL" => "BE",
        "IRL" => "IE",
        "PRT" => "PT",
        "GRC" => "GR",
        "HUN" => "HU",
        "ROU" => "RO",
        "ZAF" => "ZA",
        "EGY" => "EG",
        "NGA" => "NG",
        "PAK" => "PK",
        "BGD" => "BD",
        "KAZ" => "KZ",
        "IRN" => "IR",
        "PRK" => "KP",
        "SYR" => "SY",
        "CUB" => "CU",
        "AFG" => "AF",
        "LUX" => "LU",
        "ISL" => "IS",
        "EST" => "EE",
        "LVA" => "LV",
        "LTU" => "LT",
        "BGR" => "BG",
        "HRV" => "HR",
        "SVK" => "SK",
        "SVN" => "SI",
        "SRB" => "RS",
        "MDA" => "MD",
        "GEO" => "GE",
        "ARM" => "AM",
        "AZE" => "AZ",
        "UZB" => "UZ",
        "KHM" => "KH",
        "LAO" => "LA",
        "MMR" => "MM",
        "LKA" => "LK",
        "NPL" => "NP",
        "MNG" => "MN",
        "QAT" => "QA",
        "KWT" => "KW",
        "OMN" => "OM",
        "BHR" => "BH",
        "JOR" => "JO",
        "PER" => "PE",
        "ECU" => "EC",
        "URY" => "UY",
        "CRI" => "CR",
        "PAN" => "PA",
        "MAR" => "MA",
        "KEN" => "KE",
        _ => return String::new(),
    }
    .to_string()
}
