//! OpenSSH `config` and `known_hosts` import.
//!
//! The parser is intentionally a practical subset: concrete `Host` blocks,
//! global options, `Host *` fallbacks, `HostName`, `User`, `Port`,
//! `IdentityFile`, `ProxyJump`, and Local/Remote/Dynamic forwards. `Match`
//! blocks and `Include` are reported as warnings and skipped.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::db;

#[derive(Debug, Clone, Default)]
struct Options {
    hostname: Option<String>,
    user: Option<String>,
    port: Option<u16>,
    identity_file: Option<String>,
    identity_agent: Option<String>,
    proxy_jump: Option<String>,
    proxy_command: Option<String>,
    local_forwards: Vec<String>,
    remote_forwards: Vec<String>,
    dynamic_forwards: Vec<String>,
}

impl Options {
    fn set(&mut self, key: &str, value: &str, warnings: &mut Vec<String>) {
        let value = unquote(value.trim());
        if value.is_empty() {
            return;
        }
        match key {
            "hostname" => {
                if self.hostname.is_none() {
                    self.hostname = Some(value.to_owned());
                }
            }
            "user" => {
                if self.user.is_none() {
                    self.user = Some(value.to_owned());
                }
            }
            "port" => {
                if self.port.is_none() {
                    match value.parse::<u16>() {
                        Ok(port) if port > 0 => self.port = Some(port),
                        _ => warnings.push(format!("忽略无效端口：{value}")),
                    }
                }
            }
            "identityagent" => {
                if !value.eq_ignore_ascii_case("none") && self.identity_agent.is_none() {
                    self.identity_agent = Some(value.to_owned());
                }
            }
            "identityfile" => {
                if value.eq_ignore_ascii_case("none") {
                    return;
                }
                if self.identity_file.is_none() {
                    self.identity_file = Some(value.to_owned());
                } else {
                    warnings.push("一个 Host 配置了多个 IdentityFile，导入时只使用第一个".to_owned());
                }
            }
            "proxyjump" => {
                if !value.eq_ignore_ascii_case("none") && self.proxy_jump.is_none() {
                    self.proxy_jump = Some(value.to_owned());
                }
            }
            "localforward" => self.local_forwards.push(value.to_owned()),
            "remoteforward" => self.remote_forwards.push(value.to_owned()),
            "dynamicforward" => self.dynamic_forwards.push(value.to_owned()),
            "proxycommand" => {
                if !value.eq_ignore_ascii_case("none") && self.proxy_command.is_none() {
                    self.proxy_command = Some(value.to_owned());
                }
            }
            _ => {}
        }
    }

    fn merge_forwards(&mut self, other: &Options) {
        self.local_forwards.extend(other.local_forwards.iter().cloned());
        self.remote_forwards.extend(other.remote_forwards.iter().cloned());
        self.dynamic_forwards.extend(other.dynamic_forwards.iter().cloned());
    }

    fn merge_missing(&mut self, other: &Options) {
        if self.hostname.is_none() {
            self.hostname = other.hostname.clone();
        }
        if self.user.is_none() {
            self.user = other.user.clone();
        }
        if self.port.is_none() {
            self.port = other.port;
        }
        if self.identity_file.is_none() {
            self.identity_file = other.identity_file.clone();
        }
        if self.identity_agent.is_none() {
            self.identity_agent = other.identity_agent.clone();
        }
        if self.proxy_jump.is_none() {
            self.proxy_jump = other.proxy_jump.clone();
        }
        if self.proxy_command.is_none() {
            self.proxy_command = other.proxy_command.clone();
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForwardSpec {
    pub kind: String,
    pub bind_host: String,
    pub bind_port: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_port: Option<u16>,
}

#[derive(Debug, Clone)]
pub struct ConfigHost {
    pub name: String,
    pub hostname: String,
    pub user: String,
    pub port: u16,
    pub identity_file: Option<String>,
    pub identity_agent: Option<String>,
    pub proxy_jump: Option<String>,
    pub forwards: Vec<ForwardSpec>,
}

#[derive(Debug, Default)]
pub struct ParsedConfig {
    pub hosts: Vec<ConfigHost>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct KnownHostRecord {
    pub host: String,
    pub port: u16,
    pub key_type: String,
    pub public_key: String,
    pub fingerprint: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRequest {
    #[serde(default)]
    pub config_path: Option<String>,
    #[serde(default)]
    pub known_hosts_path: Option<String>,
    #[serde(default = "default_true")]
    pub import_hosts: bool,
    #[serde(default = "default_true")]
    pub import_known_hosts: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PreviewHost {
    name: String,
    host: String,
    port: u16,
    username: String,
    auth_method: String,
    has_key: bool,
    jump: Vec<String>,
    forwards: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Preview {
    config_path: String,
    known_hosts_path: String,
    hosts: Vec<PreviewHost>,
    known_hosts: usize,
    forwards: usize,
    warnings: Vec<String>,
}

fn default_user() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .ok()
        .filter(|u| !u.trim().is_empty())
        .unwrap_or_else(|| "root".to_owned())
}

fn home_dir() -> Option<PathBuf> {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .ok()
        .map(PathBuf::from)
}

fn expand_path(raw: &str) -> PathBuf {
    let raw = raw.trim();
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        if let Some(home) = home_dir() {
            return home.join(rest);
        }
    }
    if raw == "~" {
        if let Some(home) = home_dir() {
            return home;
        }
    }
    PathBuf::from(raw)
}

type MaybeText<'a> = std::option::Option<&'a str>;

fn resolve_path(value: MaybeText<'_>, default: &str) -> PathBuf {
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        Some(value) => expand_path(value),
        None => expand_path(default),
    }
}

fn unquote(value: &str) -> &str {
    let value = value.trim();
    if value.len() >= 2 {
        let bytes = value.as_bytes();
        if (bytes[0] == b'"' && bytes[value.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[value.len() - 1] == b'\'')
        {
            return &value[1..value.len() - 1];
        }
    }
    value
}

fn split_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    if let Some((key, value)) = line.split_once('=') {
        let key = key.trim();
        if !key.is_empty() {
            return Some((key.to_ascii_lowercase(), value.trim().to_owned()));
        }
    }
    let mut parts = line.splitn(2, char::is_whitespace);
    let key = parts.next()?.trim();
    let value = parts.next().unwrap_or("").trim();
    Some((key.to_ascii_lowercase(), value.to_owned()))
}

/// Parses an OpenSSH config; `hostname` is used for `%d` expansion.
fn parse_config_with_home(text: &str, home: Option<&Path>) -> ParsedConfig {
    let mut warnings = Vec::new();
    let mut global = Options::default();
    let mut defaults = Options::default();
    let mut blocks: Vec<(Vec<String>, Options)> = Vec::new();
    let mut current: Option<(Vec<String>, Options)> = None;
    let mut in_match = false;

    for (index, line) in text.lines().enumerate() {
        let Some((key, value)) = split_line(line) else {
            continue;
        };
        match key.as_str() {
            "host" => {
                if let Some(block) = current.take() {
                    blocks.push(block);
                }
                in_match = false;
                let mut aliases = Vec::new();
                let mut wildcard = false;
                let mut negated = false;
                for pattern in value.split_whitespace() {
                    if pattern.starts_with('!') {
                        negated = true;
                    } else if pattern.contains('*') || pattern.contains('?') {
                        wildcard = true;
                    } else if !pattern.is_empty() {
                        aliases.push(pattern.to_owned());
                    }
                }
                if aliases.is_empty() && wildcard && !negated {
                    current = Some((vec!["*".to_owned()], Options::default()));
                } else if aliases.is_empty() {
                    current = None;
                } else {
                    current = Some((aliases, Options::default()));
                }
            }
            "match" => {
                if let Some(block) = current.take() {
                    blocks.push(block);
                }
                in_match = true;
                warnings.push(format!("第 {} 行的 Match 块未导入", index + 1));
            }
            "include" => {
                warnings.push(format!("第 {} 行的 Include 未展开：{value}", index + 1));
            }
            _ => {
                if in_match {
                    continue;
                }
                let target = match current.as_mut() {
                    Some((_, options)) => options,
                    None => {
                        if blocks.is_empty() {
                            &mut global
                        } else {
                            &mut defaults
                        }
                    }
                };
                target.set(&key, &value, &mut warnings);
            }
        }
    }
    if let Some(block) = current.take() {
        blocks.push(block);
    }

    let mut hosts: Vec<ConfigHost> = Vec::new();
    let mut index_by_name: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (aliases, options) in &blocks {
        if aliases.len() == 1 && aliases[0] == "*" {
            defaults.merge_missing(options);
            defaults.merge_forwards(options);
        }
    }
    for (aliases, mut options) in blocks {
        if aliases.len() == 1 && aliases[0] == "*" {
            continue;
        }
        // First wins within the imported config; Host * options fill gaps.
        options.merge_missing(&defaults);
        options.merge_forwards(&defaults);
        options.merge_missing(&global);
        options.merge_forwards(&global);
        for alias in aliases {
            let block = options.clone();
            let hostname = block
                .hostname
                .clone()
                .unwrap_or_else(|| alias.clone())
                .replace("%h", &alias);
            let user = block.user.clone().unwrap_or_else(default_user);
            let port = block.port.unwrap_or(22);
            let proxy_jump = match block.proxy_jump.clone() {
                Some(jump) => Some(jump),
                None => match block.proxy_command.as_deref() {
                    Some(command) => match translate_proxy_command(command) {
                        ProxyCommand::Jump(jump) => Some(jump),
                        ProxyCommand::Direct => None,
                        ProxyCommand::Unsupported => {
                            warnings.push(format!("{alias}: ProxyCommand 暂不支持，已忽略"));
                            None
                        }
                    },
                    None => None,
                },
            };
            let identity_file = block.identity_file.as_ref().map(|raw| {
                let expanded = raw.replace("%d", &home.map(|h| h.to_string_lossy().into_owned()).unwrap_or_default());
                let path = expand_path(&expanded);
                if path.is_relative() {
                    if let Some(home) = home {
                        return home.join(".ssh").join(path).to_string_lossy().into_owned();
                    }
                }
                path.to_string_lossy().into_owned()
            });
            let mut forwards = Vec::new();
            let mut seen_forwards = std::collections::HashSet::new();
            for spec in &block.local_forwards {
                match parse_forward(spec, "local") {
                    Ok(fwd) if seen_forwards.insert(format!("local:{}:{}:{}:{:?}", fwd.bind_host, fwd.bind_port, fwd.target_host.clone().unwrap_or_default(), fwd.target_port)) => forwards.push(fwd),
                    Ok(_) => {}
                    Err(e) => warnings.push(format!("{alias}: LocalForward {spec} 无效：{e}")),
                }
            }
            for spec in &block.remote_forwards {
                match parse_forward(spec, "remote") {
                    Ok(fwd) if seen_forwards.insert(format!("remote:{}:{}:{}:{:?}", fwd.bind_host, fwd.bind_port, fwd.target_host.clone().unwrap_or_default(), fwd.target_port)) => forwards.push(fwd),
                    Ok(_) => {}
                    Err(e) => warnings.push(format!("{alias}: RemoteForward {spec} 无效：{e}")),
                }
            }
            for spec in &block.dynamic_forwards {
                match parse_dynamic(spec) {
                    Ok(fwd) if seen_forwards.insert(format!("dynamic:{}:{}", fwd.bind_host, fwd.bind_port)) => forwards.push(fwd),
                    Ok(_) => {}
                    Err(e) => warnings.push(format!("{alias}: DynamicForward {spec} 无效：{e}")),
                }
            }
            if let Some(existing) = index_by_name.get(&alias).copied() {
                // A later block fills only what the first left out.
                let target = &mut hosts[existing];
                if target.hostname == alias {
                    target.hostname = hostname;
                }
                if target.identity_file.is_none() {
                    target.identity_file = identity_file;
                }
                if target.identity_agent.is_none() {
                    target.identity_agent = block.identity_agent.clone();
                }
                if target.proxy_jump.is_none() {
                    target.proxy_jump = proxy_jump.clone();
                }
                target.forwards.extend(forwards);
            } else {
                index_by_name.insert(alias.clone(), hosts.len());
                hosts.push(ConfigHost {
                    name: alias,
                    hostname,
                    user,
                    port,
                    identity_file,
                    identity_agent: block.identity_agent.clone(),
                    proxy_jump,
                    forwards,
                });
            }
        }
    }

    ParsedConfig { hosts, warnings }
}

enum ProxyCommand {
    Jump(String),
    Direct,
    Unsupported,
}

/// Translates the common ProxyCommand forms that Ferry can honor:
/// `ssh -W %h:%p jump` becomes a jump host, and nc/connect forms are direct.
fn translate_proxy_command(command: &str) -> ProxyCommand {
    let command = command.trim();
    let args: Vec<&str> = command.split_whitespace().collect();
    let Some(program) = args.first() else {
        return ProxyCommand::Unsupported;
    };
    let base = program.rsplit(['/', '\\']).next().unwrap_or(program);
    if base == "nc" || base == "netcat" || base == "ncat" || base == "connect" {
        return if command.contains("%h") && command.contains("%p") {
            ProxyCommand::Direct
        } else {
            ProxyCommand::Unsupported
        };
    }
    if base == "socat" && command.contains("%h") && command.contains("%p") {
        return ProxyCommand::Direct;
    }
    if base != "ssh" {
        return ProxyCommand::Unsupported;
    }
    let mut user: Option<String> = None;
    let mut port: Option<String> = None;
    let mut destination: Option<String> = None;
    let mut has_forward = false;
    let mut index = 1;
    while index < args.len() {
        match args[index] {
            "-W" => {
                has_forward = true;
                index += 2;
            }
            "-l" => {
                user = args.get(index + 1).map(|value| (*value).to_owned());
                index += 2;
            }
            "-p" => {
                port = args.get(index + 1).map(|value| (*value).to_owned());
                index += 2;
            }
            "-o" | "-i" | "-F" | "-J" | "-c" | "-m" | "-O" | "-S" => {
                index += 2;
            }
            value if value.starts_with('-') => index += 1,
            value => {
                if destination.is_none() {
                    destination = Some(value.to_owned());
                }
                index += 1;
            }
        }
    }
    if !has_forward {
        return ProxyCommand::Unsupported;
    }
    match destination {
        Some(host) => {
            let mut token = String::new();
            if let Some(user) = user {
                token.push_str(&user);
                token.push('@');
            }
            token.push_str(&host);
            if let Some(port) = port {
                token.push(':');
                token.push_str(&port);
            }
            ProxyCommand::Jump(token)
        }
        None => ProxyCommand::Unsupported,
    }
}

fn parse_bind(value: &str) -> Result<(String, u16), String> {
    let value = value.trim();
    if let Some(rest) = value.strip_prefix('[') {
        let (host, tail) = rest.split_once(']').ok_or_else(|| "IPv6 地址缺少 ]".to_owned())?;
        let port = tail
            .strip_prefix(':')
            .ok_or_else(|| "缺少端口".to_owned())?
            .parse::<u16>()
            .map_err(|_| "端口无效".to_owned())?;
        return Ok((host.to_owned(), port));
    }
    match value.rsplit_once(':') {
        Some((host, port)) => {
            if host.contains(':') {
                return Err("IPv6 地址请使用 [addr]:port".to_owned());
            }
            let port = port.parse::<u16>().map_err(|_| "端口无效".to_owned())?;
            if port == 0 {
                return Err("端口无效".to_owned());
            }
            let host = if host.is_empty() { "127.0.0.1" } else { host };
            Ok((host.to_owned(), port))
        }
        None => {
            let port = value.parse::<u16>().map_err(|_| "端口无效".to_owned())?;
            if port == 0 {
                return Err("端口无效".to_owned());
            }
            Ok(("127.0.0.1".to_owned(), port))
        }
    }
}

fn parse_forward(value: &str, kind: &str) -> Result<ForwardSpec, String> {
    let mut parts = value.split_whitespace();
    let bind = parts.next().ok_or_else(|| "缺少监听端口".to_owned())?;
    let target = parts.next().ok_or_else(|| "缺少目标".to_owned())?;
    let (bind_host, bind_port) = parse_bind(bind)?;
    let (target_host, target_port) = parse_target(target)?;
    Ok(ForwardSpec {
        kind: kind.to_owned(),
        bind_host,
        bind_port,
        target_host: Some(target_host),
        target_port: Some(target_port),
    })
}

fn parse_dynamic(value: &str) -> Result<ForwardSpec, String> {
    let bind = value.split_whitespace().next().ok_or_else(|| "缺少监听端口".to_owned())?;
    let (bind_host, bind_port) = parse_bind(bind)?;
    Ok(ForwardSpec {
        kind: "dynamic".to_owned(),
        bind_host,
        bind_port,
        target_host: None,
        target_port: None,
    })
}

fn parse_target(value: &str) -> Result<(String, u16), String> {
    let value = value.trim();
    if let Some(rest) = value.strip_prefix('[') {
        let (host, tail) = rest.split_once(']').ok_or_else(|| "IPv6 地址缺少 ]".to_owned())?;
        let port = tail
            .strip_prefix(':')
            .ok_or_else(|| "缺少端口".to_owned())?
            .parse::<u16>()
            .map_err(|_| "端口无效".to_owned())?;
        return Ok((host.to_owned(), port));
    }
    let (host, port) = value.rsplit_once(':').ok_or_else(|| "缺少端口".to_owned())?;
    let port = port.parse::<u16>().map_err(|_| "端口无效".to_owned())?;
    if host.is_empty() || port == 0 {
        return Err("目标无效".to_owned());
    }
    Ok((host.to_owned(), port))
}

/// Parses a config file's text.
pub fn parse_config(text: &str) -> ParsedConfig {
    parse_config_with_home(text, home_dir().as_deref())
}

/// Parses `known_hosts`; hashed entries and wildcard patterns are skipped.
pub fn parse_known_hosts(text: &str) -> (Vec<KnownHostRecord>, Vec<String>) {
    let mut records = Vec::new();
    let mut warnings = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut hashed = 0usize;
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('@') {
            warnings.push(format!("第 {} 行的 known_hosts 标记未导入", index + 1));
            continue;
        }
        let mut parts = line.split_whitespace();
        let host_field = parts.next().unwrap_or("");
        let key_type = parts.next().unwrap_or("");
        let key_data = parts.next().unwrap_or("");
        if host_field.is_empty() || key_type.is_empty() || key_data.is_empty() {
            continue;
        }
        let openssh = format!("{key_type} {key_data}");
        let public_key = match russh::keys::PublicKey::from_openssh(&openssh) {
            Ok(key) => match key.to_openssh() {
                Ok(text) => text,
                Err(_) => {
                    warnings.push(format!("第 {} 行的公钥无法解析", index + 1));
                    continue;
                }
            },
            Err(_) => {
                warnings.push(format!("第 {} 行的公钥无法解析", index + 1));
                continue;
            }
        };
        let fingerprint = match russh::keys::PublicKey::from_openssh(&openssh) {
            Ok(key) => key
                .fingerprint(russh::keys::HashAlg::Sha256)
                .to_string(),
            Err(_) => continue,
        };
        for pattern in host_field.split(',') {
            let pattern = pattern.trim();
            if pattern.is_empty() {
                continue;
            }
            if pattern.starts_with('|') {
                hashed += 1;
                continue;
            }
            if pattern.contains('*') || pattern.contains('?') || pattern.starts_with('!') {
                warnings.push(format!("忽略通配 known_hosts 条目：{pattern}"));
                continue;
            }
            let (host, port) = if let Some(rest) = pattern.strip_prefix('[') {
                match rest.split_once("]:") {
                    Some((host, port)) => match port.parse::<u16>() {
                        Ok(port) if port > 0 => (host.to_owned(), port),
                        _ => continue,
                    },
                    None => continue,
                }
            } else {
                (pattern.to_owned(), 22)
            };
            if !seen.insert((host.clone(), port)) {
                continue;
            }
            records.push(KnownHostRecord {
                host,
                port,
                key_type: key_type.to_owned(),
                public_key: public_key.clone(),
                fingerprint: fingerprint.clone(),
            });
        }
    }
    if hashed > 0 {
        warnings.push(format!(
            "跳过 {hashed} 个哈希主机名的 known_hosts 条目（无法还原主机名）"
        ));
    }
    (records, warnings)
}

fn read_text(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("读取 {} 失败: {e}", path.display())),
    }
}

/// Reads a config, expanding `Include` globs (relative to the file).
fn read_config_file(
    path: &Path,
    depth: usize,
    seen: &mut std::collections::HashSet<PathBuf>,
    warnings: &mut Vec<String>,
) -> Result<Option<String>, String> {
    if depth > 8 {
        warnings.push(format!("Include 嵌套过深，已跳过 {}", path.display()));
        return Ok(None);
    }
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if !seen.insert(canonical) {
        warnings.push(format!("Include 重复或循环引用，已跳过 {}", path.display()));
        return Ok(None);
    }
    let Some(text) = read_text(path)? else {
        return Ok(None);
    };
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let mut out = String::new();
    for line in text.lines() {
        if let Some((key, value)) = split_line(line) {
            if key == "include" {
                for pattern in unquote(&value).split_whitespace() {
                    let expanded = expand_path(pattern);
                    let target = if expanded.is_absolute() {
                        expanded
                    } else {
                        parent.join(pattern)
                    };
                    let target_text = target.to_string_lossy().into_owned();
                    match glob::glob(&target_text) {
                        Ok(paths) => {
                            let mut matched = false;
                            for entry in paths.flatten() {
                                if !entry.is_file() {
                                    continue;
                                }
                                matched = true;
                                if let Some(sub) =
                                    read_config_file(&entry, depth + 1, seen, warnings)?
                                {
                                    out.push_str(&sub);
                                    out.push('\n');
                                }
                            }
                            if !matched {
                                warnings.push(format!("Include 未匹配到文件：{pattern}"));
                            }
                        }
                        Err(e) => warnings.push(format!("Include 模式无效：{pattern}（{e}）")),
                    }
                }
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    Ok(Some(out))
}

fn load_request(payload: &str) -> Result<(ImportRequest, PathBuf, PathBuf), String> {
    let request: ImportRequest =
        serde_json::from_str(payload).map_err(|e| format!("导入参数格式错误: {e}"))?;
    let config_path = resolve_path(request.config_path.as_deref(), "~/.ssh/config");
    let known_path = resolve_path(request.known_hosts_path.as_deref(), "~/.ssh/known_hosts");
    Ok((request, config_path, known_path))
}

pub fn preview(payload: &str) -> Result<String, String> {
    let (request, config_path, known_path) = load_request(payload)?;
    let mut warnings = Vec::new();
    let mut hosts = Vec::new();
    let mut forwards = 0usize;
    if request.import_hosts {
        let mut file_warnings = Vec::new();
        if let Some(text) = read_config_file(
            &config_path,
            0,
            &mut std::collections::HashSet::new(),
            &mut file_warnings,
        )? {
            warnings.append(&mut file_warnings);
            let parsed = parse_config(&text);
            warnings.extend(parsed.warnings);
            for host in parsed.hosts {
                forwards += host.forwards.len();
                hosts.push(PreviewHost {
                    name: host.name,
                    host: host.hostname,
                    port: host.port,
                    username: host.user,
                    auth_method: if host.identity_file.is_some() {
                        "key".to_owned()
                    } else if host.identity_agent.is_some() {
                        "agent".to_owned()
                    } else {
                        "password".to_owned()
                    },
                    has_key: host.identity_file.is_some(),
                    jump: host
                        .proxy_jump
                        .as_deref()
                        .map(|j| j.split(',').map(|s| s.trim().to_owned()).collect())
                        .unwrap_or_default(),
                    forwards: host.forwards.len(),
                });
            }
        } else {
            warnings.push(format!("未找到 {}", config_path.display()));
        }
    }
    let mut known_hosts = 0usize;
    if request.import_known_hosts {
        if let Some(text) = read_text(&known_path)? {
            let (records, mut warns) = parse_known_hosts(&text);
            known_hosts = records.len();
            warnings.append(&mut warns);
        } else {
            warnings.push(format!("未找到 {}", known_path.display()));
        }
    }
    let preview = Preview {
        config_path: config_path.to_string_lossy().into_owned(),
        known_hosts_path: known_path.to_string_lossy().into_owned(),
        hosts,
        known_hosts,
        forwards,
        warnings,
    };
    serde_json::to_string(&preview).map_err(|e| e.to_string())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ImportResult {
    imported: usize,
    skipped: usize,
    forwards: usize,
    known_hosts: usize,
    warnings: Vec<String>,
}

fn normalize_jump_token(token: &str) -> (Option<String>, String, Option<u16>) {
    let token = token.trim();
    let (user, rest) = match token.split_once('@') {
        Some((user, rest)) => (Some(user.to_owned()), rest),
        None => (None, token),
    };
    if let Some(inner) = rest.strip_prefix('[') {
        if let Some((host, port)) = inner.split_once("]:") {
            return (user, host.to_owned(), port.parse().ok());
        }
    }
    if rest.matches(':').count() == 1 {
        if let Some((host, port)) = rest.split_once(':') {
            return (user, host.to_owned(), port.parse().ok());
        }
    }
    (user, rest.to_owned(), None)
}

pub fn apply(payload: &str) -> Result<String, String> {
    let (request, config_path, known_path) = load_request(payload)?;
    let mut warnings = Vec::new();
    let conn = db::open_db()?;
    let existing = db::list_hosts(&conn)?;
    let mut existing_names: std::collections::HashSet<String> =
        existing.iter().map(|h| h.name.clone()).collect();
    let mut by_name: std::collections::HashMap<String, String> = existing
        .iter()
        .map(|h| (h.name.to_lowercase(), h.id.clone()))
        .collect();
    let mut by_host_port: std::collections::HashMap<(String, u16), String> = existing
        .iter()
        .map(|h| ((h.host.to_lowercase(), h.port), h.id.clone()))
        .collect();

    let parsed = if request.import_hosts {
        let mut file_warnings = Vec::new();
        match read_config_file(
            &config_path,
            0,
            &mut std::collections::HashSet::new(),
            &mut file_warnings,
        )? {
            Some(text) => {
                warnings.append(&mut file_warnings);
                Some(parse_config(&text))
            }
            None => {
                warnings.push(format!("未找到 {}", config_path.display()));
                None
            }
        }
    } else {
        None
    };
    let mut imported = 0usize;
    let mut skipped = 0usize;
    let mut forward_count = 0usize;
    if let Some(parsed) = &parsed {
        warnings.extend(parsed.warnings.clone());
        for spec in &parsed.hosts {
            if existing_names.contains(&spec.name) {
                skipped += 1;
                warnings.push(format!("跳过已存在的主机：{}", spec.name));
                continue;
            }
            let input = db::HostInput {
                id: None,
                name: spec.name.clone(),
                host: spec.hostname.clone(),
                port: Some(spec.port),
                username: spec.user.clone(),
                protocol: Some("ssh".to_owned()),
                auth_method: if spec.identity_file.is_some() {
                    "key".to_owned()
                } else if spec.identity_agent.is_some() {
                    "agent".to_owned()
                } else {
                    "password".to_owned()
                },
                password: None,
                key_path: spec.identity_file.clone(),
                passphrase: None,
                jump_ids: None,
                group: None,
                tags: None,
                favorite: None,
            };
            match db::save_host(&conn, input) {
                Ok(view) => {
                    existing_names.insert(spec.name.clone());
                    by_name.insert(spec.name.to_lowercase(), view.id.clone());
                    by_host_port.insert((spec.hostname.to_lowercase(), spec.port), view.id);
                    imported += 1;
                }
                Err(e) => warnings.push(format!("导入 {} 失败：{e}", spec.name)),
            }
        }

        // Resolve ProxyJump aliases after every host exists.
        for spec in &parsed.hosts {
            let Some(jump) = &spec.proxy_jump else {
                continue;
            };
            let Some(id) = by_name.get(&spec.name.to_lowercase()).cloned() else {
                continue;
            };
            let mut jump_ids = Vec::new();
            for token in jump.split(',') {
                let (user, host, port) = normalize_jump_token(token);
                let key = host.to_lowercase();
                let jump_id = by_name.get(&key).cloned().or_else(|| {
                    if let Some(port) = port {
                        by_host_port.get(&(key.clone(), port)).cloned()
                    } else {
                        let matches: Vec<String> = by_host_port
                            .iter()
                            .filter(|((hostname, _), _)| hostname == &key)
                            .map(|(_, id)| id.clone())
                            .collect();
                        if matches.len() == 1 {
                            Some(matches[0].clone())
                        } else {
                            None
                        }
                    }
                });
                if let Some(jump_id) = jump_id {
                    if jump_id != id {
                        jump_ids.push(jump_id);
                    }
                } else {
                    let _ = (user, port);
                    warnings.push(format!("{} 的跳板机 {} 未在配置中找到，已跳过", spec.name, token));
                }
            }
            if !jump_ids.is_empty() {
                let input = db::HostInput {
                    id: Some(id),
                    name: spec.name.clone(),
                    host: spec.hostname.clone(),
                    port: Some(spec.port),
                    username: spec.user.clone(),
                    protocol: Some("ssh".to_owned()),
                    auth_method: if spec.identity_file.is_some() {
                        "key".to_owned()
                    } else if spec.identity_agent.is_some() {
                        "agent".to_owned()
                    } else {
                        "password".to_owned()
                    },
                    password: None,
                    key_path: spec.identity_file.clone(),
                    passphrase: None,
                    jump_ids: Some(jump_ids),
                    group: None,
                    tags: None,
                    favorite: None,
                };
                if let Err(e) = db::save_host(&conn, input) {
                    warnings.push(format!("保存 {} 的跳板机失败：{e}", spec.name));
                }
            }
        }

        // Port forwards, skipping duplicates already stored for the host.
        for spec in &parsed.hosts {
            let Some(host_id) = by_name.get(&spec.name.to_lowercase()).cloned() else {
                continue;
            };
            let existing_forwards = db::list_port_forwards(&conn, &host_id).unwrap_or_default();
            for forward in &spec.forwards {
                let duplicate = existing_forwards.iter().any(|f| {
                    f.kind == forward.kind
                        && f.bind_host == forward.bind_host
                        && f.bind_port == forward.bind_port
                        && f.target_host == forward.target_host
                        && f.target_port == forward.target_port
                });
                if duplicate {
                    continue;
                }
                let input = db::PortForwardInput {
                    id: None,
                    host_id: host_id.clone(),
                    kind: forward.kind.clone(),
                    bind_host: Some(forward.bind_host.clone()),
                    bind_port: forward.bind_port,
                    target_host: forward.target_host.clone(),
                    target_port: forward.target_port,
                    auto_start: Some(false),
                };
                match db::save_port_forward(&conn, input) {
                    Ok(_) => forward_count += 1,
                    Err(e) => warnings.push(format!("导入转发失败：{e}")),
                }
            }
        }
    }

    let mut known_count = 0usize;
    if request.import_known_hosts {
        if let Some(text) = read_text(&known_path)? {
            let (records, mut warns) = parse_known_hosts(&text);
            warnings.append(&mut warns);
            for record in records {
                match db::import_known_host(
                    &conn,
                    &record.host,
                    record.port,
                    &record.key_type,
                    &record.public_key,
                    &record.fingerprint,
                ) {
                    Ok(true) => known_count += 1,
                    Ok(false) => {}
                    Err(e) => warnings.push(format!("导入 known_hosts 失败：{e}")),
                }
            }
        } else {
            warnings.push(format!("未找到 {}", known_path.display()));
        }
    }

    let result = ImportResult {
        imported,
        skipped,
        forwards: forward_count,
        known_hosts: known_count,
        warnings,
    };
    serde_json::to_string(&result).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hosts_defaults_keys_and_forwards() {
        let text = r#"
User globaluser
Host alpha
  HostName alpha.example.com
  Port 2222
  IdentityFile ~/.ssh/alpha
  LocalForward 8080 localhost:80
  DynamicForward 1080

Host beta gamma
  HostName beta.example.com
  User gpavolut
  ProxyJump alpha

Host agentbox
  HostName agent.example.com
  IdentityAgent SSH_AUTH_SOCK

Host proxied
  HostName proxied.example.com
  ProxyCommand ssh -W %h:%p jumpbox

Host directnc
  HostName nc.example.com
  ProxyCommand nc %h %p

Host *
  IdentityFile ~/.ssh/default
"#;
        let parsed = parse_config_with_home(text, Some(Path::new("/home/tester")));
        assert_eq!(parsed.hosts.len(), 6);
        let alpha = parsed.hosts.iter().find(|h| h.name == "alpha").unwrap();
        assert_eq!(alpha.hostname, "alpha.example.com");
        assert_eq!(alpha.port, 2222);
        assert_eq!(alpha.user, "globaluser");
        assert!(alpha
            .identity_file
            .as_deref()
            .unwrap()
            .ends_with("/.ssh/alpha"));
        assert_eq!(alpha.forwards.len(), 2);
        assert_eq!(alpha.forwards[0].kind, "local");
        assert_eq!(alpha.forwards[1].kind, "dynamic");

        let beta = parsed.hosts.iter().find(|h| h.name == "beta").unwrap();
        assert_eq!(beta.user, "gpavolut");
        assert_eq!(beta.port, 22);
        assert_eq!(beta.proxy_jump.as_deref(), Some("alpha"));
        assert!(beta
            .identity_file
            .as_deref()
            .is_some_and(|p| p.ends_with("/.ssh/default")));
        assert!(parsed.hosts.iter().any(|h| h.name == "gamma"));
        let agent = parsed.hosts.iter().find(|h| h.name == "agentbox").unwrap();
        assert!(agent.identity_agent.is_some());
        let agent_only =
            parse_config_with_home("Host a\n  IdentityAgent SSH_AUTH_SOCK\n", Some(Path::new("/home/tester")));
        let a = agent_only.hosts.iter().find(|h| h.name == "a").unwrap();
        assert!(a.identity_file.is_none());
        assert!(a.identity_agent.is_some());
        let proxied = parsed.hosts.iter().find(|h| h.name == "proxied").unwrap();
        assert_eq!(proxied.proxy_jump.as_deref(), Some("jumpbox"));
        let direct = parsed.hosts.iter().find(|h| h.name == "directnc").unwrap();
        assert!(direct.proxy_jump.is_none());
    }

    #[test]
    fn parses_known_hosts_and_skips_hashed() {
        let text = r#"
example.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAINiDprO7ez5ll10BnYgQ4WP1jmZj2zcV5sF5UyAtoE/T
[example.com]:2222 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAINiDprO7ez5ll10BnYgQ4WP1jmZj2zcV5sF5UyAtoE/T
|1|abc|def ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAINiDprO7ez5ll10BnYgQ4WP1jmZj2zcV5sF5UyAtoE/T
*.example.net ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAINiDprO7ez5ll10BnYgQ4WP1jmZj2zcV5sF5UyAtoE/T
"#;
        let (records, warnings) = parse_known_hosts(text);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].host, "example.com");
        assert_eq!(records[0].port, 22);
        assert!(records[0].fingerprint.starts_with("SHA256:"));
        assert_eq!(records[1].port, 2222);
        assert!(warnings.iter().any(|w| w.contains("哈希")));
    }

    #[test]
    fn expands_include_and_wildcard_forwards() {
        let dir = std::env::temp_dir().join(format!(
            "ferry-ssh-config-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(dir.join("inc")).unwrap();
        std::fs::write(
            dir.join("config"),
            "Include inc/*\nHost alpha\n  HostName alpha.example\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("inc").join("extra"),
            "Host beta\n  HostName beta.example\n  User beta-user\n",
        )
        .unwrap();
        let mut warnings = Vec::new();
        let text = read_config_file(
            &dir.join("config"),
            0,
            &mut std::collections::HashSet::new(),
            &mut warnings,
        )
        .unwrap()
        .unwrap();
        let parsed = parse_config_with_home(&text, Some(Path::new("/home/tester")));
        assert_eq!(parsed.hosts.len(), 2);
        assert!(parsed.hosts.iter().any(|h| h.name == "beta"));

        let text = "Host *\n  LocalForward 9999 localhost:9\nHost alpha\n  HostName a.example\n";
        let parsed = parse_config_with_home(text, Some(Path::new("/home/tester")));
        let alpha = parsed.hosts.iter().find(|h| h.name == "alpha").unwrap();
        assert_eq!(alpha.forwards.len(), 1);
        assert_eq!(alpha.forwards[0].bind_port, 9999);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn parses_ipv6_forwards() {
        let fwd = parse_forward("[::1]:8080 [2001:db8::1]:80", "local").unwrap();
        assert_eq!(fwd.bind_host, "::1");
        assert_eq!(fwd.bind_port, 8080);
        assert_eq!(fwd.target_host.as_deref(), Some("2001:db8::1"));
        assert_eq!(fwd.target_port, Some(80));
    }
}
