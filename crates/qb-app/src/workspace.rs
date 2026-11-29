//! Official and relay workflows share infrastructure, never identity or configuration files.
use crate::{
    config_io::{self, Edit},
    domain::*,
    error::{GateError, Result},
    repository::Repository,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub fn snapshot() -> Result<Workspace> {
    crate::sessions::refresh()?;
    let db = Repository::open()?;
    let mut environments = db.list::<Environment>("environments")?;
    for e in &mut environments {
        e.config_state = configuration_state(&db, e).unwrap_or_else(|_| "unreadable".into());
    }
    let mut credentials = db.list::<Credential>("credentials")?;
    for c in &mut credentials {
        c.available = db.key(&c.id).is_ok();
        if !c.available {
            c.masked = "需要重新填写".into();
        }
    }
    // 撤掉的扩展（2026-09-29 的酒馆）的老安装行：行留在库里，不列出来。
    let mut installations = crate::extensions::visible_installations(
        db.list::<ExtensionInstallation>("installations")?,
    );
    for i in &mut installations {
        i.state =
            crate::extensions::installation_state(&db, i).unwrap_or_else(|_| "unverified".into());
    }
    Ok(Workspace {
        launch_plans: db.plans()?,
        providers: db.list("providers")?,
        credentials,
        environments,
        sessions: db.list("sessions")?,
        operations: db.list("operations")?,
        installations,
        migration_notes: db
            .meta("legacy-v1")?
            .map(|s| serde_json::from_str(&s))
            .transpose()?
            .unwrap_or_default(),
    })
}

fn next_revision(db: &Repository, table: &str, id: &str) -> Result<u32> {
    let list = db.list::<serde_json::Value>(table)?;
    Ok(list
        .iter()
        .find(|v| v["id"] == id)
        .and_then(|v| v["revision"].as_u64())
        .unwrap_or(0) as u32
        + 1)
}
fn check_revision(db: &Repository, table: &str, id: &str, expected: u32) -> Result<u32> {
    let next = next_revision(db, table, id)?;
    if next > 1 && next - 1 != expected {
        return Err(GateError::Other(
            "记录已在别处更新，请刷新后重试；草稿已保留".into(),
        ));
    }
    Ok(next)
}
pub fn provider_save(p: Provider) -> Result<Provider> {
    provider_save_in(&Repository::open()?, p)
}
/// 同上，用给的库（导入链接的编排在临时库上测，单测不碰真实状态）。
pub fn provider_save_in(db: &Repository, mut p: Provider) -> Result<Provider> {
    db.transaction(|| {
        if p.name.trim().is_empty() {
            return Err(GateError::Other("请填写服务商名称".into()));
        }
        p.base_url = crate::endpoint::endpoint_base(&p.base_url)?;
        if p.id.is_empty() {
            p.id = config_io::id();
        }
        p.revision = check_revision(db, "providers", &p.id, p.revision)?;
        db.put("providers", &p.id, &p)?;
        for mut e in db
            .list::<Environment>("environments")?
            .into_iter()
            .filter(|e| e.provider_id == p.id)
        {
            e.revision += 1;
            e.config_state = "saved".into();
            db.set_environment(&e)?;
        }
        Ok(p)
    })
}
pub fn credential_save(c: Credential, action: &str, key: Option<&str>) -> Result<Credential> {
    credential_save_in(&Repository::open()?, c, action, key)
}
/// 同上，用给的库。
pub fn credential_save_in(
    db: &Repository,
    mut c: Credential,
    action: &str,
    key: Option<&str>,
) -> Result<Credential> {
    db.transaction(|| {
        if c.id.is_empty() {
            c.id = config_io::id();
        }
        c.revision = check_revision(db, "credentials", &c.id, c.revision)?;
        if c.label.trim().is_empty() {
            return Err(GateError::Other("请输入凭证名称".into()));
        }
        if let Ok(old) = db.get::<Credential>("credentials", &c.id) {
            if old.provider_id != c.provider_id
                && db
                    .list::<Environment>("environments")?
                    .iter()
                    .any(|e| e.credential_id.as_deref() == Some(&c.id))
            {
                return Err(GateError::Other(
                    "此凭证已被环境引用，不能更换所属服务商；请新建凭证".into(),
                ));
            }
        }

        let sealed = match action {
            "replace" => {
                let key = key
                    .filter(|k| !k.trim().is_empty())
                    .ok_or_else(|| GateError::Other("请填写新的 API Key".into()))?;
                crate::secret::seal(key.trim())?
            }
            "keep" => db.sealed(&c.id)?,
            "clear" => String::new(),
            _ => return Err(GateError::Other("凭证操作必须为保留、替换或清除".into())),
        };
        let plain = crate::secret::open(&sealed);
        c.masked = plain.as_deref().map(crate::relay::mask).unwrap_or_default();
        c.available = plain.is_some();
        db.set_credential(&c, &sealed)?;
        for mut e in db
            .list::<Environment>("environments")?
            .into_iter()
            .filter(|e| e.credential_id.as_deref() == Some(&c.id))
        {
            e.revision += 1;
            e.config_state = "saved".into();
            db.set_environment(&e)?;
        }
        Ok(c)
    })
}
pub fn environment_save(mut e: Environment) -> Result<Environment> {
    let db = Repository::open()?;
    // 桌面端从 0.18.0 起可以有独立中转环境 —— 走的是它自己的
    // 「第三方网关」部署模式，见 [`desktop_gateway_json`]。
    // 0.17.0 之前这里直接回绝，因为 configuration_files 还不会写它那份配置。
    reject_if_no_relay_path(e.client)?;
    if e.name.trim().is_empty() {
        return Err(GateError::Other("请填写使用环境名称".into()));
    }
    if !["responses", "chat"].contains(&e.wire_api.as_str())
        || !["env_key", "bearer_token", "none"].contains(&e.auth_style.as_str())
    {
        return Err(GateError::Other("协议或认证方式无效".into()));
    }
    if e.id.is_empty() {
        e.id = config_io::id();
    }
    e.revision = check_revision(&db, "environments", &e.id, e.revision)?;
    if e.revision > 1 && db.get::<Environment>("environments", &e.id)?.client != e.client {
        return Err(GateError::Other(
            "已建立环境的客户端不能更换，请复制为一个新环境".into(),
        ));
    }

    e.config_dir = crate::config_io::environment_dir(&db.root, &e.id)?
        .display()
        .to_string();
    e.applied_revision = if e.revision > 1 {
        db.get::<Environment>("environments", &e.id)?
            .applied_revision
    } else {
        None
    };
    e.config_state = "saved".into();
    db.set_environment(&e)?;
    Ok(e)
}

pub fn endpoint(base: &str, path: &str) -> Result<String> {
    let base = crate::endpoint::endpoint_base(base)?;
    let path = path
        .trim_start_matches('/')
        .strip_prefix("v1/")
        .unwrap_or(path.trim_start_matches('/'));
    if base.ends_with("/v1") {
        Ok(format!("{base}/{path}"))
    } else {
        Ok(format!("{base}/v1/{path}"))
    }
}

/// 这个环境实际该用的 base_url。
///
/// 走本机路由的环境**不看 provider 上那个地址** —— 那个是站点的,
/// 而走路由的意义就是客户端不直接连站点。见 [`Environment::via_router`]。
///
/// ⛔ 端口写死成 [`local_router::DEFAULT_PORT`]:配置文件是落到磁盘上的,
/// 换个端口起路由会让已经写好的那份指向一个没人听的端口,而客户端报的是
/// 「连不上」,完全看不出是端口对不上。要支持自定义端口的话,
/// 端口得先变成环境自己的字段,再让这里和启动那一步都读它。
fn env_base(p: &Provider, e: &Environment) -> Result<String> {
    if e.via_router {
        let base =
            crate::local_router::client_base_url(e.client, crate::local_router::DEFAULT_PORT);
        return client_base(&base, e.client);
    }
    client_base(&p.base_url, e.client)
}

/// 走本机路由的那个环境的 id。**一个软件一个,固定。**
///
/// 固定 id 而不是每次新建:使用者点「启动」是想跑起来,不是想收藏一堆
/// 长得一样的环境。固定下来之后重复点只会复用同一份配置目录。
pub fn router_environment_id(client: Client) -> String {
    let c = match client {
        Client::ClaudeCode => "claude-code",
        Client::ClaudeDesktop => "claude-desktop",
        Client::Codex => "codex",
        // 阶段 4 的两档中转命令行。
        Client::GeminiCli => "gemini-cli",
        Client::GrokBuild => "grok-build",
        // 永远建不出来（`router_environment` 入口就拒绝），id 只是让报错里有个名字。
        Client::Antigravity => "antigravity",
        Client::AntigravityIde => "antigravity-ide",
    };
    format!("qb-router-{c}")
}

/// 反重力没有中转路径：它把 API 端点写死在自己的 `app.asar` 里
/// （`--api_server_url` / `--cloud_code_endpoint`），只认 Google 登录。
/// 中转侧的每个入口都调这一句拒绝，**不许静默建一份指错地方的配置**。
pub fn reject_if_no_relay_path(client: Client) -> Result<()> {
    if client.is_antigravity() {
        return Err(GateError::Other(
            "反重力没有中转路径：它的 API 端点写死在客户端程序里、只认 Google 登录，本机路由和中转环境都换不了它的上游。它只能作为官方账户启动。"
                .into(),
        ));
    }
    Ok(())
}

/// 本机路由那个 provider 的 id。整机一个。
pub const ROUTER_PROVIDER_ID: &str = "qb-router";

/// 拿到(必要时建出)这个软件走本机路由的那个环境。
///
/// # 为什么是自动建而不是让使用者先去建一个
///
/// 这个环境里没有一个字段是使用者能自由选的:base_url 是路由的地址、
/// Key 由路由替换、协议由软件决定。让使用者先手配一遍,配错了还起不来
/// —— 而正确答案只有一个。(手配环境的「服务商与环境」旧页 2026-09-27 已经删了。)
///
/// 会保留的是**使用者后来改过的部分**:已经存在就只补齐那几个非填不可的
/// 字段(见下面那几行),名字、模型、工作目录一律不动。
pub fn router_environment(client: Client) -> Result<Environment> {
    reject_if_no_relay_path(client)?;
    let db = Repository::open()?;
    if db.get::<Provider>("providers", ROUTER_PROVIDER_ID).is_err() {
        db.put(
            "providers",
            ROUTER_PROVIDER_ID,
            &Provider {
                id: ROUTER_PROVIDER_ID.into(),
                name: "本机路由".into(),
                base_url: format!("http://127.0.0.1:{}", crate::local_router::DEFAULT_PORT),
                website: String::new(),
                note: "中转站页面自动建的。地址由本机路由决定，改这里不生效。".into(),
                tags: vec!["本机路由".into()],
                favorite: false,
                revision: 1,
                topup_per_usd: None,
            },
        )?;
    }
    let id = router_environment_id(client);
    let existing = db.get::<Environment>("environments", &id).ok();
    let mut e = existing.clone().unwrap_or(Environment {
        id: id.clone(),
        name: match client {
            Client::Codex => "Codex · 走本机路由",
            Client::ClaudeDesktop => "Claude 桌面端 · 走本机路由",
            Client::ClaudeCode => "Claude Code · 走本机路由",
            Client::GeminiCli => "Gemini CLI · 走本机路由",
            Client::GrokBuild => "Grok Build · 走本机路由",
            // 上面 `reject_if_no_relay_path` 已经拦下；这一支只是让 match 完整。
            Client::Antigravity | Client::AntigravityIde => "反重力 · 没有中转路径",
        }
        .into(),
        client,
        provider_id: ROUTER_PROVIDER_ID.into(),
        credential_id: None,
        model: String::new(),
        small_model: String::new(),
        wire_api: if matches!(client, Client::Codex | Client::GrokBuild) {
            "responses"
        } else {
            "chat"
        }
        .into(),
        auth_style: if matches!(
            client,
            Client::Codex | Client::GrokBuild | Client::GeminiCli
        ) {
            "env_key"
        } else {
            "bearer_token"
        }
        .into(),
        revision: 0,
        applied_revision: None,
        config_dir: String::new(),
        config_state: "saved".into(),
        via_router: true,
    });
    // 这几项是这个环境之所以成立的条件,每次都按回去 —— 使用者在别处
    // 把它们改歪了(比如把 provider 换成某个站点),下一次启动会打回原样,
    // 而不是带着一份指错地方的配置起客户端。
    e.id = id;
    e.client = client;
    e.provider_id = ROUTER_PROVIDER_ID.into();
    e.via_router = true;
    if existing
        .as_ref()
        .is_some_and(|old| serde_json::to_value(old).ok() == serde_json::to_value(&e).ok())
    {
        return Ok(e);
    }
    environment_save(e)
}

/// 这个客户端要的 base_url 长什么样。
///
/// | 客户端 | 带不带 `/v1` | 为什么 |
/// |---|---|---|
/// | Claude Code | **不带** | 它自己往后面接 `/v1/messages` |
/// | Claude 桌面端 | **不带** | 同上 —— 它把 `inferenceGatewayBaseUrl` 当前缀，自己接 `/v1/...` |
/// | Codex | 带 | 它按 OpenAI 那套，base 就到 `/v1` 为止 |
/// | Grok Build（阶段 4） | 带 | 同 Codex，它只接 `/responses` |
/// | Gemini CLI（阶段 4） | **不带** | `GOOGLE_GEMINI_BASE_URL` 是前缀，它自己接 `/v1beta/...` |
///
/// ⛔ 桌面端这一档 0.17.0 之前落在 Codex 那个分支上(多接了一个 `/v1`)。
/// 当时看不出症状,因为桌面端根本起不来;现在起得来了,多一段就是 404,
/// 而错误信息里完全看不出多了什么。
pub fn client_base(raw: &str, client: Client) -> Result<String> {
    let base = crate::endpoint::endpoint_base(raw)?;
    Ok(
        if matches!(
            client,
            Client::ClaudeCode | Client::ClaudeDesktop | Client::GeminiCli
        ) {
            base.strip_suffix("/v1").unwrap_or(&base).to_string()
        } else if base.ends_with("/v1") {
            base
        } else {
            format!("{base}/v1")
        },
    )
}

fn official_dir(client: Client, id: &str) -> Result<PathBuf> {
    if client == Client::ClaudeDesktop {
        return Err(GateError::Other("桌面端无需迁移 Code 配置".into()));
    }
    if client.is_antigravity() {
        return Err(GateError::Other(
            "反重力的官方目录里没有可迁移的 API 配置（它只认 Google 登录）".into(),
        ));
    }
    if client == Client::Codex {
        return Ok(dirs::home_dir().unwrap_or_default().join(".codex"));
    }
    if id.is_empty() {
        Ok(dirs::home_dir().unwrap_or_default().join(".claude"))
    } else {
        crate::accounts::validate_label(id)?;
        Ok(crate::accounts::AccountRoots::current().slot_dir(id))
    }
}
struct OfficialMigration {
    edits: Vec<Edit>,
    base: String,
    model: String,
    small: String,
    key: Option<String>,
    style: String,
}
fn official_migration(client: Client, dir: &Path) -> Result<Option<OfficialMigration>> {
    let mut has_residue = false;
    let mut result = OfficialMigration {
        edits: vec![],
        base: String::new(),
        model: String::new(),
        small: String::new(),
        key: None,
        style: "env_key".into(),
    };
    if client == Client::ClaudeCode {
        let path = dir.join("settings.json");
        let expected = config_io::read_optional(&path)?;
        let mut value = config_io::parse_object(expected.as_deref())?;
        if let Some(env) = value.get_mut("env").and_then(|v| v.as_object_mut()) {
            if [
                "CLAUDE_CODE_USE_BEDROCK",
                "CLAUDE_CODE_USE_VERTEX",
                "CLAUDE_CODE_USE_FOUNDRY",
            ]
            .iter()
            .any(|k| env.contains_key(*k))
            {
                return Err(GateError::Other(
                    "此官方目录使用云平台认证，请先在原客户端处理；未自动移除未知配置".into(),
                ));
            }
            has_residue = [
                "ANTHROPIC_BASE_URL",
                "ANTHROPIC_API_KEY",
                "ANTHROPIC_AUTH_TOKEN",
            ]
            .iter()
            .any(|k| {
                env.get(*k)
                    .is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty()))
            });
            result.base = env
                .get("ANTHROPIC_BASE_URL")
                .and_then(|v| v.as_str())
                .unwrap_or("https://api.anthropic.com")
                .into();
            result.model = env
                .get("ANTHROPIC_MODEL")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .into();
            result.small = env
                .get("ANTHROPIC_SMALL_FAST_MODEL")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .into();
            result.key = env
                .get("ANTHROPIC_AUTH_TOKEN")
                .or_else(|| env.get("ANTHROPIC_API_KEY"))
                .and_then(|v| v.as_str())
                .map(String::from);
            if env.contains_key("ANTHROPIC_AUTH_TOKEN") {
                result.style = "bearer_token".into();
            }
            for field in [
                "ANTHROPIC_BASE_URL",
                "ANTHROPIC_API_KEY",
                "ANTHROPIC_AUTH_TOKEN",
                "ANTHROPIC_MODEL",
                "ANTHROPIC_SMALL_FAST_MODEL",
                "ANTHROPIC_DEFAULT_OPUS_MODEL",
                "ANTHROPIC_DEFAULT_SONNET_MODEL",
                "ANTHROPIC_DEFAULT_HAIKU_MODEL",
            ] {
                env.remove(field);
            }
        }
        result.edits.push(Edit {
            path,
            expected,
            body: Some(serde_json::to_vec_pretty(&value)?),
        });
    } else {
        let path = dir.join("config.toml");
        let expected = config_io::read_optional(&path)?;
        let text = String::from_utf8(expected.clone().unwrap_or_default())
            .map_err(|e| GateError::Other(e.to_string()))?;
        let mut doc = text
            .parse::<toml_edit::DocumentMut>()
            .map_err(|e| GateError::Other(e.to_string()))?;
        let provider = doc
            .get("model_provider")
            .and_then(|v| v.as_str())
            .unwrap_or("openai")
            .to_string();
        has_residue = provider != "openai"
            || doc.get("forced_login_method").and_then(|v| v.as_str()) == Some("api")
            || doc
                .get("model_providers")
                .and_then(|v| v.get(&provider))
                .is_some();
        result.base = doc
            .get("model_providers")
            .and_then(|v| v.get(&provider))
            .and_then(|v| v.get("base_url"))
            .and_then(|v| v.as_str())
            .unwrap_or(if provider == "openai" {
                "https://api.openai.com/v1"
            } else {
                ""
            })
            .to_string();
        result.model = doc
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .into();
        if let Some(p) = doc.get("model_providers").and_then(|v| v.get(&provider)) {
            result.key = p
                .get("experimental_bearer_token")
                .and_then(|v| v.as_str())
                .map(String::from);
        }
        doc.remove("model_provider");
        doc.remove("model");
        doc.remove("forced_login_method");
        if let Some(table) = doc
            .get_mut("model_providers")
            .and_then(|t| t.as_table_mut())
        {
            table.remove(&provider);
        }
        result.edits.push(Edit {
            path,
            expected,
            body: Some(doc.to_string().into_bytes()),
        });
        let auth = dir.join("auth.json");
        if let Some(bytes) = config_io::read_optional(&auth)? {
            let v = config_io::object(
                std::str::from_utf8(&bytes).map_err(|e| GateError::Other(e.to_string()))?,
            )?;
            if let Some(key) = v["OPENAI_API_KEY"].as_str().filter(|s| !s.is_empty()) {
                if v.get("tokens").is_some() {
                    return Err(GateError::Other("认证文件混有 API 与 OAuth 数据，请使用客户端原生登录处理；未复制或删除 OAuth".into()));
                }
                has_residue = true;
                result.key = Some(key.into());
                result.edits.push(Edit {
                    path: auth,
                    expected: Some(bytes),
                    body: None,
                });
            }
        }
    }
    // 查不到残留是一个**答案**（这个目录走的是官方身份），不是错误（2026-09-25）。原来这里回 Err，
    // 「检查官方目录」对一个干净目录弹红色报错，界面上那句「没有查到残留」永远到不了。
    if !has_residue {
        return Ok(None);
    }
    result.base = crate::endpoint::endpoint_base(&result.base)?;
    Ok(Some(result))
}

const NO_RESIDUE: &str = "没有发现可迁移的 API 配置，官方配置未改动";
fn previews(edits: Vec<Edit>, revision: u32) -> Vec<ConfigPreview> {
    let fingerprint = config_io::fingerprint(&edits, revision);
    edits
        .into_iter()
        .map(|e| ConfigPreview {
            path: e.path.display().to_string(),
            before: redacted_text(&e.expected),
            after: redacted_text(&e.body),
            fingerprint: fingerprint.clone(),
        })
        .collect()
}
/// 预览要改哪几个文件。**查不到残留时回空清单**，界面照实说「没有查到 API 配置残留」。
pub fn official_preview(client: Client, id: &str) -> Result<Vec<ConfigPreview>> {
    Ok(official_migration(client, &official_dir(client, id)?)?
        .map(|m| previews(m.edits, 0))
        .unwrap_or_default())
}
pub fn official_migrate(client: Client, id: &str, fingerprint: &str) -> Result<String> {
    if crate::sessions::list().iter().any(|s| {
        s.context.identity_kind == IdentityKind::Official
            && s.context.client == client
            && s.state == "running"
    }) {
        return Err(GateError::Other(
            "请先停止此客户端的官方会话，再迁移配置".into(),
        ));
    }
    let db = Repository::open()?;
    let migration = official_migration(client, &official_dir(client, id)?)?
        .ok_or_else(|| GateError::Other(NO_RESIDUE.into()))?;
    crate::sessions::ensure_verified(|s| {
        s.context.identity_kind == IdentityKind::Official && s.context.client == client
    })?;
    if config_io::fingerprint(&migration.edits, 0) != fingerprint {
        return Err(GateError::Other(
            "配置在预览后发生变化，请重新检查迁移预览".into(),
        ));
    }

    let p = Provider {
        id: config_io::id(),
        name: format!(
            "{} · 原官方目录 API",
            if id.is_empty() { "默认" } else { id }
        ),
        base_url: migration.base,
        website: String::new(),
        note: "从原官方配置目录显式迁移".into(),
        tags: vec!["迁移".into()],
        favorite: false,
        revision: 1,
        topup_per_usd: None,
    };
    let credential = migration.key.as_deref().map(|key| Credential {
        id: config_io::id(),
        provider_id: p.id.clone(),
        label: "迁移凭证".into(),
        masked: crate::relay::mask(key),
        available: true,
        revision: 1,
    });
    let eid = config_io::id();
    let env = Environment {
        id: eid.clone(),
        name: p.name.clone(),
        provider_id: p.id.clone(),
        credential_id: credential.as_ref().map(|c| c.id.clone()),
        client,
        model: migration.model,
        small_model: migration.small,
        wire_api: "responses".into(),
        auth_style: migration.style,
        config_dir: crate::config_io::environment_dir(&db.root, &eid)?
            .display()
            .to_string(),
        revision: 1,
        applied_revision: None,
        config_state: "saved".into(),
        // 从官方配置迁上来的是直连那家站点的环境，不是走本机路由的。
        via_router: false,
    };
    crate::repository::commit_database(&db, migration.edits, |_| {
        db.put("providers", &p.id, &p)?;
        if let Some(c) = &credential {
            db.set_credential(c, &crate::secret::seal(migration.key.as_deref().unwrap())?)?;
        }
        db.set_environment(&env)
    })?;
    Ok(format!(
        "已迁移到中转环境 {}；原配置已留恢复记录，官方 OAuth 凭证未复制",
        env.name
    ))
}
fn meta(p: &Provider, e: &Environment) -> crate::relay::ProviderMeta {
    crate::relay::ProviderMeta {
        slug: "qb_relay".into(),
        name: p.name.clone(),
        base_url: p.base_url.clone(),
        model: (!e.model.is_empty()).then(|| e.model.clone()),
        small_fast_model: (!e.small_model.is_empty()).then(|| e.small_model.clone()),
        wire_api: if e.wire_api == "chat" {
            crate::relay::WireApi::Chat
        } else {
            crate::relay::WireApi::Responses
        },
        auth_style: match e.auth_style.as_str() {
            "bearer_token" => crate::relay::AuthStyle::BearerToken,
            "none" => crate::relay::AuthStyle::None,
            _ => crate::relay::AuthStyle::EnvKey,
        },
    }
}

pub fn configuration_files(db: &Repository, e: &Environment) -> Result<Vec<Edit>> {
    let p: Provider = db.get("providers", &e.provider_id)?;
    let dir = crate::config_io::environment_dir(&db.root, &e.id)?;
    let key = if e.auth_style == "none" {
        None
    } else if e.via_router {
        // 路由会把客户端的鉴权头整个换掉,这里填什么都到不了站点 ——
        // 但不能留空,留空客户端会转去走官方 OAuth。见 ROUTER_KEY。
        Some(crate::local_router::ROUTER_KEY.to_string())
    } else {
        e.credential_id
            .as_deref()
            .map(|id| db.key(id))
            .transpose()?
    };
    if e.auth_style != "none" && key.is_none() {
        return Err(GateError::Other("请为此中转环境选择可用凭证".into()));
    }
    let mut m = meta(&p, e);
    m.base_url = env_base(&p, e)?;
    let mut edits = Vec::new();
    match e.client {
        Client::ClaudeCode => {
            let path = dir.join("settings.json");
            config_io::read_object(&path)?;
            let old = config_io::read_optional(&path)?;
            let text = String::from_utf8(old.clone().unwrap_or_default())
                .map_err(|e| GateError::Other(e.to_string()))?;
            let mut body =
                config_io::object(&crate::relay::claude_settings_json(&text, &m, None)?)?;
            // Keys are injected into the child only; they are not duplicated into the profile JSON.
            // 中转不归 IP 门禁管（见 `LaunchTarget::gated`），所以这里既不写入
            // 会话内 hook，也要摘掉旧版本留下的那一份 —— 不摘的话它会继续
            // 逐次拦下中转请求，而界面上没有任何地方说得清为什么。
            crate::gate::hook::strip_from(&mut body);
            // 阶段 4：聚合模型列进 `/model`（`relay::client_models`）。写不进去（使用者的 modelPicker 形状不对）
            // 不挡启动，原因记下来给路由设置那一节显示。
            let problem = crate::relay::client_models::claude_model_picker(
                &mut body,
                &crate::aggregate_published::listed(db, Client::ClaudeCode),
            )
            .err()
            .map(|e| e.to_string());
            crate::aggregate_published::set_problem(db, Client::ClaudeCode, problem.as_deref())?;
            edits.push(Edit {
                path,
                expected: old,
                body: Some(serde_json::to_vec_pretty(&body)?),
            });
        }
        Client::Codex => {
            if e.wire_api != "responses" {
                return Err(GateError::Other(
                    "当前 Codex 客户端使用 Responses 协议；Chat 协议可诊断但不能启动为 Codex 环境"
                        .into(),
                ));
            }
            let path = dir.join("config.toml");
            let old = config_io::read_optional(&path)?;
            let text = String::from_utf8(old.clone().unwrap_or_default())
                .map_err(|e| GateError::Other(e.to_string()))?;
            let existing = text
                .parse::<toml_edit::DocumentMut>()
                .map_err(|e| GateError::Other(format!("原配置 TOML 无效：{e}")))?;
            if e.via_router && e.model.trim().is_empty() {
                m.model = existing
                    .get("model")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
            }
            // 原配置解析不了时它报错、不写（阶段 4 起，原来会从空文档重写）。
            let mut doc = crate::relay::codex_config_toml(&text, &m, None)?
                .parse::<toml_edit::DocumentMut>()
                .map_err(|e| GateError::Other(e.to_string()))?;
            // 中转环境一律 API-Key 模式：占位 Key 由路由换成线路自己的。官方 turn-state
            // 识别**不再走环境目录**（0.24.7 起直接作用于账户槽位，见 `usecase::turnstate_ops`），
            // 所以这里没有「官方分支」。
            doc["forced_login_method"] = toml_edit::value("api");
            doc["cli_auth_credentials_store"] = toml_edit::value("file");
            if e.auth_style == "none" {
                if let Some(table) = doc["model_providers"]["qb_relay"].as_table_mut() {
                    table.remove("env_key");
                }
            } else {
                doc["model_providers"]["qb_relay"]["env_key"] = toml_edit::value("OPENAI_API_KEY");
            }
            doc["model_providers"]["qb_relay"]["requires_openai_auth"] = toml_edit::value(false);
            // 阶段 4：聚合模型写进 Codex 的模型目录（自带那一份 + 聚合的行），`model_catalog_json` 指过去；
            // 聚合关了就拿掉自己的指针、删掉目录文件。写不成不挡启动，原因记下来。
            let problem = codex_catalog_edit(db, &dir, &mut doc, &mut edits)
                .err()
                .map(|e| e.to_string());
            crate::aggregate_published::set_problem(db, Client::Codex, problem.as_deref())?;
            edits.push(Edit {
                path,
                expected: old,
                body: Some(doc.to_string().into_bytes()),
            });
            let auth = dir.join("auth.json");
            let old_auth = config_io::read_optional(&auth)?;
            if let Some(old) = old_auth.clone() {
                let value = config_io::object(
                    &String::from_utf8(old).map_err(|e| GateError::Other(e.to_string()))?,
                )?;
                if value.get("tokens").is_some_and(|tokens| !tokens.is_null()) {
                    return Err(GateError::Other(
                        "中转环境目录出现 OAuth 凭证，已阻断启动；请检查目录来源".into(),
                    ));
                }
            }
            if e.via_router {
                // Desktop account/read expects API login state. This is only the public
                // loopback placeholder; the actual provider secret stays in DPAPI.
                edits.push(Edit {
                    path: auth,
                    expected: old_auth,
                    body: Some(serde_json::to_vec_pretty(&serde_json::json!({
                        "auth_mode": "apikey", "OPENAI_API_KEY": crate::local_router::ROUTER_KEY
                    }))?),
                });
            }
        }
        Client::ClaudeDesktop => {
            let path = dir.join(DESKTOP_CONFIG_FILE);
            let old = config_io::read_optional(&path)?;
            let text = String::from_utf8(old.clone().unwrap_or_default())
                .map_err(|e| GateError::Other(e.to_string()))?;
            // 阶段 4 · 直连档（使用者 2026-10-26 定的）：选了直连的那条线时，网关地址换成那个站点、
            // Key 换成那条线的**真 Key** —— 桌面端不再经过本机路由（`desktop_direct` 模块头）。
            let direct = if e.via_router {
                crate::desktop_direct::resolve(db)?
            } else {
                None
            };
            let mut body = match &direct {
                Some(t) => desktop_gateway_json(&text, &t.base_url, Some(&t.key))?,
                None => desktop_gateway_json(&text, &m.base_url, key.as_deref())?,
            };
            // 阶段 4：聚合模型列进桌面端的模型选择器（`inferenceModels`，只增删自己那几条）。
            let problem = crate::relay::client_models::desktop_inference_models(
                &mut body,
                &crate::aggregate_published::listed(db, Client::ClaudeDesktop),
            )
            .err()
            .map(|e| e.to_string());
            crate::aggregate_published::set_problem(db, Client::ClaudeDesktop, problem.as_deref())?;
            edits.push(Edit {
                path,
                expected: old,
                body: Some(serde_json::to_vec_pretty(&body)?),
            });
        }
        // 阶段 4：Gemini CLI 的配置在中转环境自己的目录里（启动时 `GEMINI_CLI_HOME` 指向它），
        // ⛔ 不碰官方 Gemini 槽位的目录。
        Client::GeminiCli => {
            let key = key.as_deref().unwrap_or(crate::local_router::ROUTER_KEY);
            let gemini = dir.join(".gemini");
            edits.push(text_edit(gemini.join(".env"), |text| {
                crate::relay::command_line::gemini_env(text, &m.base_url, key)
            })?);
            edits.push(text_edit(
                gemini.join("settings.json"),
                crate::relay::command_line::gemini_settings,
            )?);
        }
        // Grok Build 没有能挪配置目录的环境变量：写它自己的 `~\.grok\config.toml`，只动 `[model."qb-gate"]`
        // 那一张表和 `models.default`（`relay::command_line` 顶上写了为什么）。
        Client::GrokBuild => {
            let key = key.as_deref().unwrap_or(crate::local_router::ROUTER_KEY);
            let path = dirs::home_dir()
                .ok_or_else(|| GateError::Other("找不到用户目录，写不了 Grok Build 的配置".into()))?
                .join(".grok")
                .join("config.toml");
            edits.push(text_edit(path, |text| {
                crate::relay::command_line::grok_config_toml(text, &m.base_url, key, &e.model)
            })?);
        }
        Client::Antigravity | Client::AntigravityIde => {
            // `environment_save` 在入口就拒绝了这两档；到这里说明有人绕过了入口，照样拒绝。
            reject_if_no_relay_path(e.client)?;
        }
    }
    Ok(edits)
}

/// 读一个文本配置、按 `next` 算出新内容，做成一条改动（计划时读到的字节就是提交前要核对的那份）。
fn text_edit(path: PathBuf, next: impl FnOnce(&str) -> Result<String>) -> Result<Edit> {
    let old = config_io::read_optional(&path)?;
    let text = String::from_utf8(old.clone().unwrap_or_default())
        .map_err(|e| GateError::Other(e.to_string()))?;
    let body = next(&text)?;
    Ok(Edit {
        path,
        expected: old,
        body: Some(body.into_bytes()),
    })
}

/// Codex 的聚合模型目录：有聚合模型就写目录、指过去；没有就拿掉自己的指针、删掉目录文件。
/// 指针指着使用者自己的目录、找不到 Codex 命令行时回 `Err`（不写目录，`config.toml` 别的改动照常）。
fn codex_catalog_edit(
    db: &Repository,
    dir: &Path,
    doc: &mut toml_edit::DocumentMut,
    edits: &mut Vec<Edit>,
) -> Result<()> {
    use crate::relay::client_models::{codex_catalog, codex_catalog_pointer, CODEX_CATALOG_FILE};
    let listed = crate::aggregate_published::listed(db, Client::Codex);
    let path = dir.join(CODEX_CATALOG_FILE);
    let ours = path.display().to_string();
    let old = config_io::read_optional(&path)?;
    if listed.is_empty() {
        codex_catalog_pointer(doc, &ours, false)?;
        if old.is_some() {
            edits.push(Edit {
                path,
                expected: old,
                body: None,
            });
        }
        return Ok(());
    }
    let bundled = crate::aggregate_published::codex_bundled(dir)?;
    codex_catalog_pointer(doc, &ours, true)?;
    edits.push(Edit {
        path,
        expected: old,
        body: Some(serde_json::to_vec_pretty(&codex_catalog(
            &bundled, &listed,
        ))?),
    });
    Ok(())
}

/// 桌面端那份配置文件叫什么。
///
/// 跟它放 MCP 服务器的是**同一个文件** —— 所以只能并入，不能整份覆盖。
/// 覆盖掉的是使用者配了半天的 MCP，而且没有撤销。
pub const DESKTOP_CONFIG_FILE: &str = "claude_desktop_config.json";

/// 把桌面端切到「第三方网关」模式，指向 `base`。
///
/// # 这是桌面端自己的功能，不是我们发明的
///
/// `deploymentMode` / `inferenceProvider` / `inferenceGateway*` 这几个键
/// 都在桌面端自己的 `app.asar` 里（1.52386.6 上逐个核过）。它本来是给
/// 企业自建网关用的，这里借它把桌面端指到本机路由。
///
/// # ⛔ 只并入，不整份覆盖
///
/// 这个文件同时装着 `mcpServers` 和 `preferences` —— 整份写会把使用者
/// 配了半天的 MCP 抹掉，而且没有撤销。跟 `codex_auth_json` 那条是同一个教训。
///
/// # ⛔ 有两个键我们**故意不写**
///
/// | 键 | 别人写它干什么 | 为什么我们不写 |
/// |---|---|---|
/// | `disableDeploymentModeChooser` | 把「部署模式」那个选择器藏掉，防止使用者切回去 | 那是从使用者手里拿走一个开关。他想切回官方就该切得回去 |
/// | `coworkEgressAllowedHosts: ["*"]` | 放开 cowork 的出网白名单 | 这是**放宽一道安全限制**。中转站要的只是换个推理端点，不需要顺带把别的口子也打开 |
pub fn desktop_gateway_json(
    existing: &str,
    base: &str,
    key: Option<&str>,
) -> Result<serde_json::Value> {
    use crate::relay_live::patch::{json::JsonPatch, KeyPath};
    use serde_json::Value;
    // config_io::object 空文本回空对象、非对象直接报错 —— 两种都不用自己判。
    let mut root = config_io::object(existing)?;
    let key_at = |k: &str| KeyPath::new(&[k]);
    // 2026-10-25 起改在保序补丁上写（中转站重构阶段 4）：原位改值、删键用 `shift_remove` ——
    // `preserve_order` 下 `Map::remove` 是 `swap_remove`，会把使用者最后一个键挪到被删的位置。
    let mut patch = JsonPatch::default();
    patch
        .set
        .push((key_at("deploymentMode"), Value::String("3p".into())));
    patch
        .set
        .push((key_at("inferenceProvider"), Value::String("gateway".into())));
    patch.set.push((
        key_at("inferenceGatewayBaseUrl"),
        Value::String(base.trim_end_matches('/').to_string()),
    ));
    // ⛔ 认证方式写死 bearer。桌面端把这一格当成「怎么拼鉴权头」,
    // 而本机路由会把客户端带上来的头整个丢掉换成上游那把 —— 两边都不看它,
    // 但留空会让桌面端不知道该怎么拼，于是一个头都不发。
    patch.set.push((
        key_at("inferenceGatewayAuthScheme"),
        Value::String("bearer".into()),
    ));
    match key {
        Some(k) => patch
            .set
            .push((key_at("inferenceGatewayApiKey"), Value::String(k.into()))),
        // 没有 Key 就把这一格删掉,**别留一个空串** —— 空串会让桌面端
        // 发一个 `Authorization: Bearer ` 的空头,上游回 401,
        // 而错误信息看起来像 Key 不对。
        None => patch.remove.push(key_at("inferenceGatewayApiKey")),
    }
    patch.apply_to(std::path::Path::new(DESKTOP_CONFIG_FILE), &mut root)?;
    Ok(root)
}

#[derive(Serialize, ts_rs::TS)]
pub struct ConfigPreview {
    pub path: String,
    pub before: String,
    pub after: String,
    pub fingerprint: String,
}
fn redacted_text(bytes: &Option<Vec<u8>>) -> String {
    let text = String::from_utf8_lossy(bytes.as_deref().unwrap_or_default());
    text.lines()
        .map(|l| {
            if [
                "API_KEY",
                "AUTH_TOKEN",
                "bearer_token",
                "access_token",
                "refresh_token",
            ]
            .iter()
            .any(|k| l.contains(k))
            {
                "    [凭证字段已脱敏]".into()
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}
/// 把环境的配置写进它的隔离目录。现在只有本机路由那几个环境走这里（中转站页启动时）。
///
/// 原来还有「预览 → 核对指纹 → 应用」和「回滚到上一次应用」两条，都只在「服务商与环境」
/// 旧页上有入口；2026-09-27 连同那一页删了，这里也不再记回滚用的 `environment-undo:*` /
/// `applied-environment:*`。老数据里剩下的那几条没人读，恢复快照时 `Repository::restore_data` 会清掉。
pub fn apply(id: &str) -> Result<Environment> {
    let db = Repository::open()?;
    apply_in(&db, id)
}

/// 配置清单（`environments.hashes`）里认得的文件。键是存进库里的写法，值是它相对什么目录。
///
/// ⛔ 库里存的键**只许是这几个**：读回来时按键拼路径，认不出的一律拒绝 —— 不然库里写一个任意路径，
/// 「检查配置有没有被外部改过」就成了读任意文件的口子。原来只有环境目录下的四个文件名；
/// 阶段 4 加了 Gemini CLI 的两个（在环境目录的 `.gemini\` 下）和 Grok Build 的那一个（在使用者目录下）。
const MANIFEST_IN_ENV_DIR: &[&str] = &[
    "settings.json",
    "config.toml",
    DESKTOP_CONFIG_FILE,
    "auth.json",
    ".gemini/.env",
    ".gemini/settings.json",
    // 阶段 4：Codex 的聚合模型目录。
    crate::relay::client_models::CODEX_CATALOG_FILE,
];
const MANIFEST_GROK: &str = "~/.grok/config.toml";

/// 一个配置文件在清单里记成什么。环境目录下的记相对路径（`/` 分隔，顶层的就是文件名，跟原来一样）；
/// Grok Build 那份记 [`MANIFEST_GROK`]；别的记文件名（读回来时会被拒，等于「不认得」）。
fn manifest_key(env_dir: &Path, path: &Path) -> String {
    if let Ok(rel) = path.strip_prefix(env_dir) {
        return rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
    }
    if dirs::home_dir().is_some_and(|h| path == h.join(".grok").join("config.toml")) {
        return MANIFEST_GROK.to_string();
    }
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// 清单里的键换回路径。认不出的是 `None`。
fn manifest_path(env_dir: &Path, key: &str) -> Option<PathBuf> {
    if MANIFEST_IN_ENV_DIR.contains(&key) {
        return Some(
            key.split('/')
                .fold(env_dir.to_path_buf(), |p, seg| p.join(seg)),
        );
    }
    if key == MANIFEST_GROK {
        return dirs::home_dir().map(|h| h.join(".grok").join("config.toml"));
    }
    None
}

fn apply_in(db: &Repository, id: &str) -> Result<Environment> {
    let mut e: Environment = db.get("environments", id)?;
    let edits = configuration_files(db, &e)?;
    let env_dir = crate::config_io::environment_dir(&db.root, &e.id)?;
    let hashes: BTreeMap<String, String> = edits
        .iter()
        .filter_map(|e| {
            e.body.as_ref().map(|b| {
                (
                    manifest_key(&env_dir, &e.path),
                    hex::encode(Sha256::digest(b)),
                )
            })
        })
        .collect();
    e.applied_revision = Some(e.revision);
    e.config_state = "applied".into();
    crate::repository::commit_database(db, edits, |_| {
        db.conn
            .execute(
                "UPDATE environments SET hashes=?1 WHERE id=?2",
                rusqlite::params![serde_json::to_string(&hashes)?, id],
            )
            .map_err(|e| GateError::Database(e.to_string()))?;
        db.set_environment(&e)
    })?;
    Ok(e)
}
fn configuration_state(db: &Repository, e: &Environment) -> Result<String> {
    let hashes: String = db
        .conn
        .query_row(
            "SELECT hashes FROM environments WHERE id=?1",
            [&e.id],
            |r| r.get(0),
        )
        .map_err(|e| GateError::Database(e.to_string()))?;
    let hashes: BTreeMap<String, String> = serde_json::from_str(&hashes)?;
    let env_dir = crate::config_io::environment_dir(&db.root, &e.id)?;
    for (name, hash) in hashes {
        let Some(path) = manifest_path(&env_dir, &name) else {
            return Err(GateError::Other("配置清单文件名无效".into()));
        };
        let bytes = config_io::read_optional(&path)?;
        if bytes
            .as_ref()
            .map(|b| hex::encode(Sha256::digest(b)))
            .as_deref()
            != Some(&hash)
        {
            return Ok("external".into());
        }
    }
    Ok(if e.applied_revision == Some(e.revision) {
        "applied"
    } else {
        "saved"
    }
    .into())
}

/// 以中转打开桌面端之前，把正在跑的桌面端关干净。返回关掉时它有几个进程。
///
/// 桌面端是 Electron 单实例：已经在跑时再起一遍，只会把旧窗口拉到前面，
/// 新给的配置目录一个都不生效。原来 [`launch`] 只拦下来报错、让使用者自己去
/// 托盘退出；使用者的原话是「图片内的动作自己不能做吗，非要用户手动」——
/// 所以中转站那个「启动」现在先调这里替他关。
///
/// 三步，顺序有讲究：
/// 1. **面板自己起的桌面端会话按会话停**（Job Object，PID + 创建时间核验），
///    并交回它们持的租约 —— 只杀进程不交租约，租约会一直显示「有人持有」；
/// 2. 其余的（从开始菜单、托盘起的）走 [`crate::killswitch::execute_desktop`]：
///    跟一键关闭同一套证据，面板自己的祖先链一律放过，终端里的 Claude Code 不碰；
/// 3. 进程终止到真的从进程表里消失之间有延迟，**等它真的没了才返回**。
///
/// `before_closing` 在确实要关的时候调一次，调用方拿它把「正在关闭桌面端」
/// 写进操作进度 —— 没在跑就不调，界面上也就不会闪过这一句。
///
/// ⛔ 关不干净就返回 `Err`，调用方**不许接着启动**：起了也是走官方，
/// 而且没有任何报错，那正是单实例这件事最难查的地方。
pub async fn close_desktop_for_relay(
    gate_state: &crate::gate::GateState,
    before_closing: impl FnOnce(usize),
) -> Result<usize> {
    let running = crate::killswitch::desktop_processes()?;
    if running.is_empty() {
        return Ok(0);
    }
    before_closing(running.len());
    let stopped = crate::sessions::stop_matching(|s| s.context.client == Client::ClaudeDesktop)?;
    for id in &stopped {
        crate::gate::release_holder(gate_state, id)?;
    }
    let report = crate::killswitch::execute_desktop().await?;
    if !report.failed.is_empty() {
        return Err(GateError::Other(format!(
            "桌面端没关干净，没有启动：{}",
            report
                .failed
                .iter()
                .map(|(pid, why)| format!("PID {pid}：{why}"))
                .collect::<Vec<_>>()
                .join("；")
        )));
    }
    for _ in 0..8 {
        if crate::killswitch::desktop_processes()?.is_empty() {
            crate::audit::write(&format!(
                "以中转打开桌面端之前，先关掉了正在运行的桌面端（{} 个进程）",
                running.len()
            ));
            return Ok(running.len());
        }
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    }
    Err(GateError::Other(
        "桌面端没退干净，没有启动。可能是面板本身由桌面端拉起，或者读不出它的签名 —— \
         请从托盘完全退出桌面端后再点启动。"
            .into(),
    ))
}

/// `Client` 的反重力两档 → 位置表里的产品。只在这两档上调，别的客户端调它是 bug。
pub fn antigravity_product(client: Client) -> crate::install::antigravity::Product {
    use crate::install::antigravity::Product;
    match client {
        Client::AntigravityIde => Product::Ide,
        // Hub；别的客户端根本不该走到这里，按 Hub 处理只是为了让函数是全函数。
        _ => Product::Hub,
    }
}

/// 起反重力之前，把正在跑的那个产品关干净。返回关掉时它有几个进程。
///
/// 反重力是 Electron 单实例（`requestSingleInstanceLock`）+ 托盘「后台运行」：在跑的时候
/// 再起一遍，新起的进程只会把旧窗口拉到前面然后退出 —— `sessions::start` 会把它记成
/// 「启动后立即退出」，而真正在跑的那份既不归面板托管、租约也挂不上。
/// 三步与 [`close_desktop_for_relay`] 同款：
/// 1. 面板自己起的会话按会话停、交回租约；
/// 2. 其余的走 [`crate::killswitch::execute_antigravity`]：一键关闭同一套证据（按安装目录认）、
///    祖先链否决、PID + 创建时间核验；
/// 3. 等进程真的从进程表里消失才返回。
///
/// ⛔ 关不干净就返回 `Err`，调用方**不许接着启动**。
pub async fn close_antigravity_for_launch(
    product: crate::install::antigravity::Product,
    gate_state: &crate::gate::GateState,
    before_closing: impl FnOnce(usize),
) -> Result<usize> {
    let running = crate::killswitch::antigravity_processes(Some(product)).await?;
    if running.is_empty() {
        return Ok(0);
    }
    before_closing(running.len());
    let client = match product {
        crate::install::antigravity::Product::Hub => Client::Antigravity,
        crate::install::antigravity::Product::Ide => Client::AntigravityIde,
    };
    let stopped = crate::sessions::stop_matching(|s| s.context.client == client)?;
    for id in &stopped {
        crate::gate::release_holder(gate_state, id)?;
    }
    let report = crate::killswitch::execute_antigravity(Some(product)).await?;
    if !report.failed.is_empty() {
        return Err(GateError::Other(format!(
            "{}没关干净，没有启动：{}",
            product.label(),
            report
                .failed
                .iter()
                .map(|(pid, why)| format!("PID {pid}：{why}"))
                .collect::<Vec<_>>()
                .join("；")
        )));
    }
    for _ in 0..10 {
        if crate::killswitch::antigravity_processes(Some(product))
            .await?
            .is_empty()
        {
            crate::audit::write(&format!(
                "起{}之前，先关掉了正在运行的那一份（{} 个进程）",
                product.label(),
                running.len()
            ));
            return Ok(running.len());
        }
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    }
    Err(GateError::Other(format!(
        "{}没退干净，没有启动。请从托盘完全退出它后再点启动。",
        product.label()
    )))
}

/// 一个 GPT 账户槽位下 Codex 桌面端要用的两个目录：`(<槽位>\home, <槽位>\desktop)`。
///
/// `home` 是 `CODEX_HOME`（auth.json / config.toml / sessions 都在里面），
/// `desktop` 是 Electron 的 userData —— 两个是**兄弟**，不是父子。0.24 账户页
/// 裸 spawn 给的就是这一对；换成走 `sessions::start` 之后目录不能变，否则那个槽位
/// 的桌面端会在另一份 userData 上从头来过（窗口状态、缓存、登录态全丢）。
pub fn codex_slot_dirs(slot_dir: &Path) -> (PathBuf, PathBuf) {
    (slot_dir.join("home"), slot_dir.join("desktop"))
}

/// 官方配置目录里有没有 API 残留（有就拒绝以官方身份起）。
///
/// 官方 Codex 槽位被 turn-state「识别」接管时，config.toml 里的
/// `model_provider = "qb_turnstate"` 是面板自己写的、指向本机路由 —— 那正是
/// 识别开着时「起 Codex 仍是账户页那颗按钮」要走的配置，不是残留。
/// 残留检查认不出这一层（它在 L2，不认识 marker），这里替它认。
fn check_official_residue(client: Client, dir: &Path) -> Result<()> {
    let ours = client == Client::Codex
        && crate::turnstate_marker::takeover().is_some_and(|t| Path::new(&t.home) == dir);
    if !ours {
        crate::residue::check_official(client, dir)?;
    }
    Ok(())
}

/// 官方 Codex 槽位起之前、**关掉旧窗口之前**就做得了的检查：槽位目录在不在、配置里有没有 API 残留。
///
/// 原来这些都在 [`launch`] 里、`close_ours` 关掉面板起的那份**之后**才做 —— 检查不过时，
/// 旧窗口（连同它正在跑的任务）已经关了、新的也没起来（2026-09-25）。门禁那一关没挪：
/// 门禁不过时看门狗本来就会收掉归门禁的那份；注册坏了只有真起的那一刻才看得出来。
pub fn preflight_codex_official(slot_id: &str) -> Result<()> {
    let (home, _) = codex_official_dirs(slot_id)?;
    check_official_residue(Client::Codex, &home)
}

/// 官方身份的 Codex 该用哪套目录（0.25.0 起）。
///
/// `slot_id` 非空 → 那个 GPT 账户槽位；为空 → 当前激活的槽位；一个槽位都没有
/// 才退回 `~/.codex`（桌面端资料在它下面的 `desktop\`，跟 0.24 一样）。
/// 0.25.0 之前这里永远是 `~/.codex` —— 账户页因此绕开了这条门禁链、自己裸 spawn。
pub fn codex_official_dirs(slot_id: &str) -> Result<(PathBuf, PathBuf)> {
    let root = qb_accounts::codex::root();
    let slot = if slot_id.is_empty() {
        qb_accounts::codex::list(&root)?
            .slots
            .into_iter()
            .find(|s| s.active)
            .map(|s| qb_accounts::codex::directory(&root, &s.id))
            .transpose()?
    } else {
        Some(qb_accounts::codex::directory(&root, slot_id)?)
    };
    Ok(match slot {
        Some(dir) => codex_slot_dirs(&dir),
        None => {
            let home = dirs::home_dir().unwrap_or_default().join(".codex");
            let desktop = home.join("desktop");
            (home, desktop)
        }
    })
}

/// 阶段 4 的两档中转命令行（Gemini CLI、Grok Build）：配置写好（`apply`），起一个带窗口的命令行。
///
/// 不走 [`crate::launch::LaunchTarget`]：它们只走中转、不带官方身份，门禁也没给它们上锁 —— 不验 IP、不持租约、
/// IP 变了也不收（`gated = false`）。会话照样登记，中转站页看得到它在跑、停得掉。
fn launch_relay_only(
    client: Client,
    kind: IdentityKind,
    id: &str,
    working_dir: Option<String>,
) -> Result<Session> {
    if kind != IdentityKind::Relay {
        return Err(GateError::Other(
            "这个软件只走中转：QB Gate 不替它起官方身份".into(),
        ));
    }
    let working_dir = working_dir
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().display().to_string());
    if !Path::new(&working_dir).is_dir() {
        return Err(GateError::Other("工作目录不存在".into()));
    }
    let db = Repository::open()?;
    let stored: Environment = db.get("environments", id)?;
    if stored.client != client {
        return Err(GateError::Other("客户端与中转环境不匹配".into()));
    }
    let e = apply(id)?;
    let (exe, env) = match client {
        Client::GeminiCli => {
            let cli = crate::plugins::sillytavern::find_official_gemini()?;
            let p: Provider = db.get("providers", &e.provider_id)?;
            (
                cli.node,
                vec![
                    (
                        crate::sessions::GEMINI_CLI_ENTRY_ENV.to_string(),
                        cli.entry.display().to_string(),
                    ),
                    // ⛔ 指向中转环境自己的目录，不是官方 Gemini 槽位的目录。
                    ("GEMINI_CLI_HOME".to_string(), e.config_dir.clone()),
                    // `.env` 里已经写了这两项；环境变量再给一份，压过使用者全局设的同名变量。
                    ("GOOGLE_GEMINI_BASE_URL".to_string(), env_base(&p, &e)?),
                    (
                        "GEMINI_API_KEY".to_string(),
                        crate::local_router::ROUTER_KEY.to_string(),
                    ),
                ],
            )
        }
        Client::GrokBuild => (find_on_path(&["grok.exe", "grok.cmd"]).ok_or_else(|| {
            GateError::NotFound(
                "Grok Build（grok）。装好、让它在 PATH 里之后再点启动；指到本机路由的配置已经写进 ~\\.grok\\config.toml".into(),
            )
        })?, Vec::new()),
        _ => unreachable!("只有中转那一档的两个软件走这里"),
    };
    crate::sessions::start(
        LaunchContext {
            client,
            identity_kind: kind,
            identity_id: id.into(),
            config_dir: e.config_dir.clone(),
            working_dir,
        },
        &exe,
        env,
        false,
        e.revision,
    )
}

/// 在 `PATH` 里找第一个存在的文件（按 `names` 的先后、目录的先后）。
fn find_on_path(names: &[&str]) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        return names.iter().find_map(|name| {
            crate::install::macos_install::command(
                name.trim_end_matches(".exe").trim_end_matches(".cmd"),
            )
        });
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .flat_map(|dir| names.iter().map(move |n| dir.join(n)))
        .find(|p| p.is_file())
}

/// Windows 的「拒绝访问」有三副面孔：本地化文案、英文文案、HRESULT。任一命中都算。
fn looks_like_access_denied(msg: &str) -> bool {
    msg.contains("0x80070005") || msg.contains("Access is denied") || msg.contains("拒绝访问")
}

#[cfg(any(target_os = "macos", test))]
fn ensure_launch_current(state: &crate::gate::GateState, generation: u64) -> Result<()> {
    use std::sync::atomic::Ordering;
    if state.generation.load(Ordering::SeqCst) != generation
        || state.manual_paused.load(Ordering::SeqCst)
    {
        Err(GateError::Other(
            "启动等待期间门禁已关闭或发生变更，请重新启动".into(),
        ))
    } else {
        Ok(())
    }
}

#[cfg(any(target_os = "macos", test))]
async fn recheck_prepared_launch<F: std::future::Future<Output = crate::gate::judge::Judgement>>(
    state: &crate::gate::GateState,
    generation: u64,
    probe: impl FnOnce() -> F,
) -> Result<()> {
    ensure_launch_current(state, generation)?;
    let verdict = probe().await;
    ensure_launch_current(state, generation)?;
    match verdict {
        crate::gate::judge::Judgement::Allowed { .. } => Ok(()),
        crate::gate::judge::Judgement::IpUnknown => Err(GateError::IpUnknown),
        other => Err(GateError::GateRejected(other.reason())),
    }
}

pub async fn launch(
    client: Client,
    kind: IdentityKind,
    id: &str,
    working_dir: Option<String>,
    // 收 `&GateState` 而不是 `&AppState`：这里只用得到 `state.gate` 那一半，
    // 而 `AppState` 定义在 `lib.rs`（接口层）。收整个 AppState 的话，
    // 这个函数就永远搬不出 `src-tauri` —— 而它正是 `workspace.rs` 1367 行
    // 只有 4 个测试的原因。
    gate_state: &crate::gate::GateState,
) -> Result<Session> {
    if kind == IdentityKind::Relay {
        // 反重力没有中转路径；`environment_save` 已经拦下建环境，这里再兜一道。
        reject_if_no_relay_path(client)?;
    }
    if client.is_relay_only() {
        return launch_relay_only(client, kind, id, working_dir);
    }
    // 阶段 4 的两档中转软件（Gemini CLI、Grok Build）不走这里：它们没有启动目标、不持门禁租约，
    // 由 `usecase::relay_cli` 起一个带窗口的命令行。
    let target = crate::launch::LaunchTarget::of(client).ok_or_else(|| {
        GateError::Other("这个软件只走中转，从中转站页启动（它不经门禁、不持租约）".into())
    })?;
    // 中转起的是不上锁的那一份（2026-11-13，见 `LaunchTarget::gated_for`）：
    // Claude Code 的中转专用副本第一次要复制几百 MB，放到阻塞线程池里做。
    let exe = if kind == IdentityKind::Relay {
        let exe = tokio::task::spawn_blocking(move || crate::launch::resolve_relay(target))
            .await
            .map_err(|e| GateError::Other(format!("准备中转可执行文件的线程异常退出：{e}")))??;
        // 复制出来的文件不带官方那份的 Deny（实测），这里再兜一道：中转专用副本永远不许是锁着的。
        // （没有我们那条 Deny 时 `acl::unlock` 一个字都不改。）
        if client == Client::ClaudeCode {
            crate::gate::unlock_paths(std::slice::from_ref(&exe));
        }
        exe
    } else {
        crate::launch::resolve(target)?
    };
    // ⛔ 桌面端是 Electron 单实例：已经在跑的时候再起一遍，只会把旧窗口
    // 拉到前面，**新给的环境变量一个都不生效**。不拦的话症状是
    // 「点了启动，窗口是弹出来了，可它走的还是官方」—— 没有任何报错，
    // 而这正是最难查的那一类。
    if client == Client::ClaudeDesktop && kind == IdentityKind::Relay {
        let running = crate::killswitch::desktop_processes().unwrap_or_default();
        if !running.is_empty() {
            // 中转站页面的「启动」会先走 `close_desktop_for_relay` 替使用者关掉；
            // 走到这里的是别的入口，或者那一步没关干净 —— 这道拦截仍然要留。
            //
            // （这句原来行尾写成了 `\",`：续行符后面多了一对引号和逗号，
            // 界面上的报错里会夹着 `",` 和一串缩进空格。）
            return Err(GateError::Other(
                "Claude 桌面端正在运行。它是单实例的，不退干净就换不了配置目录 —— \
                 请先从托盘完全退出桌面端再启动；中转站页面的启动按钮会自动替你关掉。"
                    .into(),
            ));
        }
    }
    let working_dir = working_dir
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().display().to_string());
    if !Path::new(&working_dir).is_dir() {
        return Err(GateError::Other("工作目录不存在".into()));
    }
    let (config_dir, env, revision) = if kind == IdentityKind::Relay {
        let db = Repository::open()?;
        let stored: Environment = db.get("environments", id)?;
        if stored.client != client {
            return Err(GateError::Other("客户端与中转环境不匹配".into()));
        }
        let state = configuration_state(&db, &stored)?;
        // 直连站点的环境（`via_router == false`）只有旧版「服务商与环境」页建得出来，
        // 那一页连同「预览 / 应用」已经删了（2026-09-27），界面上也没有入口再起它们。
        if state == "external" && !stored.via_router {
            return Err(GateError::Other(
                "这个直连环境的配置已被外部修改。它是旧版「服务商与环境」页建的，那一页已经删了：请到中转站页添加线路，从那里启动".into(),
            ));
        }
        let e = if state == "applied" && !stored.via_router {
            stored
        } else {
            apply(id)?
        };
        let p: Provider = db.get("providers", &e.provider_id)?;
        let key = if e.auth_style == "none" {
            None
        } else if e.via_router {
            // 真正的 Key 由路由按当前上游换上去,子进程里这一把只是占位。
            Some(crate::local_router::ROUTER_KEY.to_string())
        } else {
            e.credential_id
                .as_deref()
                .map(|id| db.key(id))
                .transpose()?
        };
        // 三个软件各认各的「配置目录」环境变量。
        //
        // ⛔ 桌面端那一档 0.17.0 之前是 `vec![]`（一个都不给），注释说它
        // 不吃环境变量 —— **那是个没验过的假设**。实际读它的 `app.asar`：
        // 主进程启动第一件事就是 `if (process.env.CLAUDE_USER_DATA_DIR)
        // { app.setPath("userData", …) }`，而且优先级最高（它自己那套
        // 3p 目录重定位包在 `if (!process.env.CLAUDE_USER_DATA_DIR)` 里）。
        let mut env = vec![(
            match client {
                Client::Codex => "CODEX_HOME",
                Client::ClaudeDesktop => "CLAUDE_USER_DATA_DIR",
                Client::ClaudeCode => "CLAUDE_CONFIG_DIR",
                // 函数开头已经拒绝了反重力的中转身份；这里只是让 match 完整。
                Client::Antigravity | Client::AntigravityIde => {
                    return Err(GateError::Other("反重力没有中转路径".into()))
                }
                // 函数开头已经交给 `launch_relay_only` 了。
                Client::GeminiCli | Client::GrokBuild => {
                    return launch_relay_only(client, kind, id, Some(working_dir))
                }
            }
            .into(),
            e.config_dir.clone(),
        )];
        // 桌面端的端点**不走环境变量**，走它自己那份 claude_desktop_config.json
        // 里的第三方网关配置（见 [`desktop_gateway_json`]）。这里只负责把它
        // 指到我们那个目录，配置文件由 `configuration_files` 写好了。
        if client == Client::ClaudeCode {
            env.push(("ANTHROPIC_BASE_URL".into(), env_base(&p, &e)?));
            if let Some(key) = key {
                env.push((
                    if e.auth_style == "bearer_token" {
                        "ANTHROPIC_AUTH_TOKEN"
                    } else {
                        "ANTHROPIC_API_KEY"
                    }
                    .into(),
                    key,
                ));
            }
        } else if let Some(key) = key {
            env.push(("OPENAI_API_KEY".into(), key));
        }
        (e.config_dir, env, e.revision)
    } else if client.is_antigravity() {
        // 反重力（0.26.0）：Hub 的令牌在 Windows 凭据管理器里（按用户全局），目录隔离隔不开，
        // 所以不传任何配置目录变量；2026-11-28 起改成起之前把激活槽位那份登录**换**进凭据管理器
        // （`usecase::antigravity_ops::launch` 在调这里之前先关干净、做 `prepare_hub_login`；
        // 这里不回头调 usecase —— 模块环护栏钉着）。`config_dir` 只记语言服务器的数据目录，给界面看。
        //
        // ⛔ 它是 Electron 单实例 + 托盘后台运行：在跑就再起一遍，新起的只会把旧窗口拉到前面，
        // 进程不归面板托管、租约挂不上 —— 跟桌面端中转那条一样，先替使用者关干净。
        let product = antigravity_product(client);
        close_antigravity_for_launch(product, gate_state, |_| {}).await?;
        let home = dirs::home_dir().unwrap_or_default();
        // 0.30.0：**IDE** 有槽位了 —— 一个槽位一个 `--user-data-dir`（VS Code 标准开关，
        // 登录令牌在那个目录的 `state.vscdb` 里，探针 2026-09-21 核过是干净的一份）。
        // 目录经 env 带给 `sessions::desktop_arguments`，那是「按 client 给参数」的唯一一处。
        // 没有激活槽位 → 起默认那份（使用者原来的 `%APPDATA%\Antigravity IDE`），一个字不动。
        let mut env = Vec::new();
        let mut config_dir = product.data_dir(&home).display().to_string();
        if client == Client::AntigravityIde {
            let root = qb_accounts::antigravity::account::root();
            // 激活的那条账户还没有 IDE 那一半（多半是从老的 Gemini CLI 清单升上来的）：现建一个，
            // 种子同新建账户（只抄设置与快捷键，不抄登录）。原来这里退回默认资料 —— 行上点的是
            // 「登录」、磁贴上写着「槽位「X」」，登进去的却是默认那一份，那一行照旧是「IDE ·」（2026-09-25）。
            if let Some(id) = qb_accounts::antigravity::account::active_missing_ide(&root)? {
                let roaming = dirs::config_dir().unwrap_or_default();
                let seed = crate::install::antigravity::user_data_dir(
                    crate::install::antigravity::Product::Ide,
                    &roaming,
                );
                qb_accounts::antigravity::account::ensure_ide_dir(
                    &root,
                    &id,
                    seed.is_dir().then_some(seed.as_path()),
                )?;
                crate::audit::write(&format!(
                    "反重力账户 {id} 还没有 IDE 那一半，起 IDE 之前现建了一个"
                ));
            }
            if let Some((_, _, dir)) = qb_accounts::antigravity::account::active_ide(&root)? {
                std::fs::create_dir_all(&dir)?;
                env.push((
                    crate::sessions::ANTIGRAVITY_IDE_USER_DATA_ENV.to_string(),
                    dir.display().to_string(),
                ));
                config_dir = dir.display().to_string();
            }
        }
        (config_dir, env, 0)
    } else {
        let roots = crate::accounts::AccountRoots::current();
        if client != Client::Codex
            && !id.is_empty()
            && crate::accounts::active_label(&roots).as_deref() != Some(id)
        {
            return Err(GateError::Other("请先在官方账户页切换到此账户".into()));
        }
        let (dir, desktop) = if client == Client::Codex {
            let (home, desktop) = codex_official_dirs(id)?;
            (home, Some(desktop))
        } else {
            (
                crate::accounts::active_slot_dir(&roots)
                    .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".claude")),
                None,
            )
        };
        if client != Client::ClaudeDesktop {
            check_official_residue(client, &dir)?;
        }
        if client == Client::ClaudeCode {
            crate::gate::hook::ensure_for_dir(&dir)?;
        }
        let mut env = if client == Client::ClaudeDesktop {
            vec![]
        } else {
            vec![(
                if client == Client::Codex {
                    "CODEX_HOME"
                } else {
                    "CLAUDE_CONFIG_DIR"
                }
                .into(),
                dir.display().to_string(),
            )]
        };
        if let Some(desktop) = desktop {
            env.push((
                "CODEX_ELECTRON_USER_DATA_PATH".into(),
                desktop.display().to_string(),
            ));
        }
        (dir.display().to_string(), env, 0)
    };
    let mut env = env;
    if client == Client::Codex
        && !env
            .iter()
            .any(|(k, _)| k == "CODEX_ELECTRON_USER_DATA_PATH")
    {
        // The desktop app reads CODEX_HOME reliably with an explicit Electron profile.
        // A separate userData directory also keeps the user's existing desktop task alive.
        // 官方槽位那一支已经在上面给了 `<槽位>\desktop`；这里兜的是中转环境。
        env.push((
            "CODEX_ELECTRON_USER_DATA_PATH".into(),
            Path::new(&config_dir).join("desktop").display().to_string(),
        ));
    }
    if client == Client::ClaudeCode {
        env.push(("DISABLE_AUTOUPDATER".into(), "1".into()));
        if crate::settings::load().disable_telemetry {
            env.extend(
                crate::launch::TELEMETRY_OFF
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string())),
            );
        }
    }
    let holder = format!("launch-{}", config_io::id());
    // 归不归 IP 锁看身份：官方要先验 IP 解锁、持租约；中转一样都不碰（2026-11-13），
    // 它起的是上面挑好的不上锁的那一份。见 `LaunchTarget::gated_for`。
    let gated = target.gated_for(kind);
    let stops_with_gate = target.stops_with_gate(kind);
    #[cfg(target_os = "macos")]
    let generation = gate_state
        .generation
        .load(std::sync::atomic::Ordering::SeqCst);
    if gated {
        crate::gate::open_authorized_with_mode(&holder, Some(target.watch_mode()), gate_state)
            .await?;
    }
    // Windows：prepare + start 就是原来的 sessions::start，一步不差。
    let result: Result<Session> = async {
        let prepared = crate::sessions::prepare(
            LaunchContext {
                client,
                identity_kind: kind,
                identity_id: id.into(),
                config_dir,
                working_dir,
            },
            &exe,
            env,
            stops_with_gate,
            revision,
        )?;
        // Mac：终端自动化 / 钥匙串授权可能等几十秒。助手已就绪、客户端仍挂起，
        // 这时重查一次出口，但不另发租约。
        #[cfg(target_os = "macos")]
        if gated {
            recheck_prepared_launch(gate_state, generation, crate::gate::judge_now).await?;
        }
        let session = prepared.start()?;
        #[cfg(target_os = "macos")]
        if gated {
            if let Err(cancelled) = ensure_launch_current(gate_state, generation) {
                return match crate::sessions::stop(&session.id) {
                    Ok(()) => Err(cancelled),
                    Err(error) => Err(GateError::Other(format!(
                        "{cancelled}；关闭刚启动的会话失败：{error}"
                    ))),
                };
            }
        }
        Ok(session)
    }
    .await;
    // Store 版 Codex 更新后注册失效时，CreateProcessW 会回「拒绝访问 (0x80070005)」——
    // 跟账户页那条 os error 5 是同一件事，同样给可操作的说明，别让人在这里看到裸错误。
    let result = match result {
        Err(e) if client == Client::Codex && looks_like_access_denied(&e.to_string()) => Err(
            GateError::Other(qb_install::install::codex_desktop::registration_repair_message()),
        ),
        other => other,
    };
    match result {
        Ok(s) => {
            if gated {
                let mut lease = gate_state.lease.lock().unwrap();
                lease.grant_with_mode(&s.id, Vec::new(), Some(target.watch_mode()));
                lease.release_holder(&holder);
                crate::gate::lease::persist(&lease);
            }
            Ok(s)
        }
        Err(e) => {
            if gated {
                crate::gate::release_holder(gate_state, &holder)?;
            }
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn prepared_launch_rechecks_network_and_respects_cancellation_during_probe() {
        use crate::gate::{judge::Judgement, GateState};
        use std::sync::atomic::Ordering;
        let state = GateState::default();
        assert!(recheck_prepared_launch(&state, 0, || async {
            Judgement::Allowed {
                ip: "203.0.113.1".into(),
            }
        })
        .await
        .is_ok());
        assert!(matches!(
            recheck_prepared_launch(&state, 0, || async { Judgement::IpUnknown }).await,
            Err(GateError::IpUnknown)
        ));
        assert!(recheck_prepared_launch(&state, 0, || async {
            Judgement::IpNotAllowed {
                ip: "203.0.113.2".into(),
            }
        })
        .await
        .is_err());
        let cancelled = recheck_prepared_launch(&state, 0, || async {
            state.generation.fetch_add(1, Ordering::SeqCst);
            Judgement::Allowed {
                ip: "203.0.113.1".into(),
            }
        })
        .await;
        assert!(cancelled.is_err());
        assert!(recheck_prepared_launch(&state, 0, || async {
            panic!("stale launch must not probe")
        })
        .await
        .is_err());
        state.manual_paused.store(true, Ordering::SeqCst);
        assert!(recheck_prepared_launch(&state, 1, || async {
            panic!("paused launch must not probe")
        })
        .await
        .is_err());
    }

    /// GPT 槽位下桌面端的两个目录是**兄弟**（`<槽位>\home` / `<槽位>\desktop`），
    /// 跟 0.24 账户页裸 spawn 给的一模一样 —— 换启动方式不能换目录，否则桌面端
    /// 会在另一份 userData 上从头来过。
    #[test]
    fn codex_slot_dirs_are_siblings_under_the_slot() {
        let slot = Path::new(r"C:\x\codex-accounts\20260918-1");
        let (home, desktop) = codex_slot_dirs(slot);
        assert_eq!(home, slot.join("home"));
        assert_eq!(desktop, slot.join("desktop"));
        assert_eq!(home.parent(), desktop.parent(), "不是 home 下面套 desktop");
    }

    fn env(client: Client, via_router: bool) -> Environment {
        Environment {
            id: "e".into(),
            name: "e".into(),
            client,
            provider_id: "p".into(),
            credential_id: None,
            model: String::new(),
            small_model: String::new(),
            wire_api: "responses".into(),
            auth_style: "bearer_token".into(),
            revision: 1,
            applied_revision: None,
            config_dir: String::new(),
            config_state: "saved".into(),
            via_router,
        }
    }

    fn provider(base: &str) -> Provider {
        Provider {
            id: "p".into(),
            name: "p".into(),
            base_url: base.into(),
            website: String::new(),
            note: String::new(),
            tags: Vec::new(),
            favorite: false,
            revision: 1,
            topup_per_usd: None,
        }
    }

    /// 反重力没有中转路径：建环境、走本机路由这些入口都要拒绝，
    /// 拒绝的话里要说清是「端点写死在客户端里」——不是「暂不支持」。
    #[test]
    fn antigravity_has_no_relay_environment() {
        for client in [Client::Antigravity, Client::AntigravityIde] {
            let err = reject_if_no_relay_path(client).unwrap_err().to_string();
            assert!(err.contains("没有中转路径"), "{err}");
            assert!(err.contains("写死"), "{err}");
            // 有中转路径的三个照常通过。
        }
        for client in [Client::ClaudeCode, Client::ClaudeDesktop, Client::Codex] {
            assert!(reject_if_no_relay_path(client).is_ok());
        }
        // base_url 一眼认得出是「没有路」，而不是套用别的软件的前缀。
        let base = client_base_url_of(Client::Antigravity);
        assert!(
            base.contains(crate::local_router::NO_RELAY_PREFIX),
            "{base}"
        );
    }

    fn client_base_url_of(c: Client) -> String {
        crate::local_router::client_base_url(c, crate::local_router::DEFAULT_PORT)
    }

    /// 桌面端换的是**整个数据目录**，不是 base_url 那个变量。
    ///
    /// ⛔ 0.17.0 之前这一档给的是 `vec![]`，注释说桌面端不吃环境变量 ——
    /// 没验过。它的 `app.asar` 里主进程第一件事就是读 `CLAUDE_USER_DATA_DIR`，
    /// 而且优先级最高。给不上的话，桌面端会读官方那份数据目录，
    /// 于是「点了启动、窗口也起来了，可它走的还是官方」。
    #[test]
    fn the_desktop_gets_its_own_user_data_dir_rather_than_a_base_url() {
        // 三个软件各认各的键，一个都不许串。
        let keys = |c: Client| -> &'static str {
            match c {
                Client::Codex => "CODEX_HOME",
                Client::ClaudeDesktop => "CLAUDE_USER_DATA_DIR",
                Client::ClaudeCode => "CLAUDE_CONFIG_DIR",
                // 反重力不传配置目录变量（单一身份，起的就是本机那份）。
                Client::Antigravity | Client::AntigravityIde => "",
                // 阶段 4：Gemini CLI 的中转目录走 `GEMINI_CLI_HOME`（`launch_relay_only`）；Grok 没有目录变量。
                Client::GeminiCli => "GEMINI_CLI_HOME",
                Client::GrokBuild => "",
            }
        };
        assert_eq!(keys(Client::ClaudeDesktop), "CLAUDE_USER_DATA_DIR");
        assert_ne!(keys(Client::ClaudeDesktop), keys(Client::ClaudeCode));
        assert_ne!(keys(Client::ClaudeDesktop), keys(Client::Codex));
    }

    /// ⛔ 桌面端的 base 不许带 `/v1`。
    ///
    /// 它把 `inferenceGatewayBaseUrl` 当前缀，自己往后接 `/v1/...`。
    /// 多一段就是 404，而错误信息里完全看不出多了什么。
    #[test]
    fn the_desktop_base_url_carries_no_v1_suffix() {
        let got = client_base("https://relay.example.com/v1", Client::ClaudeDesktop).unwrap();
        assert!(!got.ends_with("/v1"), "{got}");
        // 跟 Claude Code 是同一档；Codex 才带。
        assert_eq!(
            got,
            client_base("https://relay.example.com/v1", Client::ClaudeCode).unwrap()
        );
        assert!(client_base("https://relay.example.com", Client::Codex)
            .unwrap()
            .ends_with("/v1"));
    }

    /// 桌面端那份配置**只并入，不整份覆盖**。
    ///
    /// 它跟 MCP 服务器共用同一个文件 —— 整份写会把使用者配了半天的 MCP
    /// 抹掉，而且没有撤销。
    #[test]
    fn writing_the_gateway_config_keeps_the_mcp_servers_that_were_already_there() {
        let existing = r#"{"mcpServers":{"fs":{"command":"npx"}},"preferences":{"theme":"dark"}}"#;
        let out = desktop_gateway_json(existing, "http://127.0.0.1:15721/cd", Some("k")).unwrap();
        assert!(out.get("mcpServers").is_some(), "MCP 被覆盖掉了：{out}");
        assert!(out.get("preferences").is_some(), "偏好被覆盖掉了：{out}");
        assert_eq!(out["deploymentMode"], "3p");
        assert_eq!(out["inferenceProvider"], "gateway");
        assert_eq!(out["inferenceGatewayBaseUrl"], "http://127.0.0.1:15721/cd");
        assert_eq!(out["inferenceGatewayApiKey"], "k");
    }

    /// ⛔ 没有 Key 时把那一格**删掉**，不留空串。
    ///
    /// 空串会让桌面端发一个 `Authorization: Bearer ` 的空头，上游回 401，
    /// 而错误信息看起来像 Key 填错了 —— 查错方向整个偏掉。
    #[test]
    fn an_absent_key_removes_the_field_instead_of_writing_an_empty_string() {
        let had = r#"{"inferenceGatewayApiKey":"old"}"#;
        let out = desktop_gateway_json(had, "http://127.0.0.1:15721/cd", None).unwrap();
        assert!(out.get("inferenceGatewayApiKey").is_none(), "{out}");
    }

    /// ⛔ 两个键我们故意不写，别让它们悄悄长回来。
    ///
    /// `disableDeploymentModeChooser` 是从使用者手里拿走一个开关；
    /// `coworkEgressAllowedHosts: ["*"]` 是放宽一道安全限制。
    /// 中转站要的只是换个推理端点，不需要顺带把别的口子也打开。
    #[test]
    fn the_gateway_config_never_widens_anything_beyond_the_endpoint() {
        let out = desktop_gateway_json("{}", "http://127.0.0.1:15721/cd", Some("k")).unwrap();
        assert!(out.get("disableDeploymentModeChooser").is_none(), "{out}");
        assert!(out.get("coworkEgressAllowedHosts").is_none(), "{out}");
    }

    /// 地址末尾的斜杠要去掉 —— 桌面端自己往后接 `/v1/...`，
    /// 留着会拼出 `//v1/messages`。
    #[test]
    fn a_trailing_slash_is_trimmed_before_it_becomes_a_double_slash() {
        let out = desktop_gateway_json("{}", "http://127.0.0.1:15721/cd/", Some("k")).unwrap();
        assert_eq!(out["inferenceGatewayBaseUrl"], "http://127.0.0.1:15721/cd");
    }

    /// 走本机路由的环境**不看 provider 上那个地址**。
    ///
    /// 看了的话，客户端会绕过路由直连站点：换上游不生效、日志里一条都不记、
    /// 熔断也永远不触发 —— 而每一发请求都成功，界面上完全正常。
    #[test]
    fn a_router_environment_points_at_the_loopback_not_at_the_station() {
        let p = provider("https://relay.example.com/v1");
        for client in [Client::ClaudeCode, Client::Codex] {
            let direct = env_base(&p, &env(client, false)).unwrap();
            let routed = env_base(&p, &env(client, true)).unwrap();
            assert!(
                direct.starts_with("https://relay.example.com"),
                "直连那条不该被改：{direct}"
            );
            assert!(
                routed.starts_with("http://127.0.0.1:"),
                "走路由那条还指着站点：{routed}"
            );
        }
    }

    /// Codex 要 `/v1`，Claude Code 不要 —— 走路由时这条规矩照旧。
    ///
    /// 两边都按自己那套拼，否则 Codex 打到 `127.0.0.1:15721/responses`
    /// （少一段 `/v1`），而 `route_of` 认的是路径尾巴，照样会认成 Codex、
    /// 照样转发出去，上游回 404 —— 错误信息里看不出少了一段。
    #[test]
    fn the_v1_suffix_follows_the_client_even_on_the_loopback() {
        let p = provider("https://relay.example.com/v1");
        let code = env_base(&p, &env(Client::ClaudeCode, true)).unwrap();
        let codex = env_base(&p, &env(Client::Codex, true)).unwrap();
        assert!(!code.ends_with("/v1"), "Claude Code 不该带 /v1：{code}");
        assert!(codex.ends_with("/v1"), "Codex 必须带 /v1：{codex}");
    }

    #[test]
    fn official_migration_requires_real_api_residue_and_never_copies_oauth() {
        let root = std::env::temp_dir().join(config_io::id());
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("config.toml"), "model='official-model'\n").unwrap();
        std::fs::write(
            root.join("auth.json"),
            br#"{"tokens":{"access_token":"synthetic-oauth"}}"#,
        )
        .unwrap();
        assert!(official_migration(Client::Codex, &root).unwrap().is_none());
        std::fs::write(
            root.join("settings.json"),
            br#"{"env":{"OTHER_SETTING":"keep"}}"#,
        )
        .unwrap();
        assert!(official_migration(Client::ClaudeCode, &root)
            .unwrap()
            .is_none());
        std::fs::write(root.join("settings.json"),br#"{"env":{"ANTHROPIC_BASE_URL":"https://example.invalid/v1","ANTHROPIC_API_KEY":"synthetic-key","OTHER_SETTING":"keep"}}"#).unwrap();
        let migration = official_migration(Client::ClaudeCode, &root)
            .unwrap()
            .expect("有 API 残留");
        assert_eq!(migration.key.as_deref(), Some("synthetic-key"));
        let after = config_io::parse_object(migration.edits[0].body.as_deref()).unwrap();
        assert_eq!(after["env"]["OTHER_SETTING"], "keep");
        assert!(after["env"].get("ANTHROPIC_API_KEY").is_none());
        assert!(std::fs::read_to_string(root.join("auth.json"))
            .unwrap()
            .contains("synthetic-oauth"));
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn router_reapply_preserves_client_changes_and_accepts_all_three_config_files() {
        let root = std::env::temp_dir().join(config_io::id());
        let db = Repository::open_in(&root).unwrap();
        let provider = Provider {
            id: "p".into(),
            name: "Fixture".into(),
            base_url: "https://unused.invalid".into(),
            website: String::new(),
            note: String::new(),
            tags: vec![],
            favorite: false,
            revision: 1,
            topup_per_usd: None,
        };
        db.put("providers", "p", &provider).unwrap();
        // 阶段 4 起多了 Gemini CLI（它的两份配置都在中转环境目录里）。Grok Build 不在这里：
        // 它写的是真实的 `~\.grok\config.toml`，单测不碰真实状态（写法在 `relay::command_line` 里测）。
        for client in [
            Client::ClaudeCode,
            Client::ClaudeDesktop,
            Client::Codex,
            Client::GeminiCli,
        ] {
            let id = router_environment_id(client);
            let dir = config_io::environment_dir(&root, &id).unwrap();
            let env = Environment {
                id: id.clone(),
                name: "Fixture".into(),
                client,
                provider_id: "p".into(),
                credential_id: None,
                model: String::new(),
                small_model: String::new(),
                wire_api: "responses".into(),
                auth_style: "env_key".into(),
                revision: 1,
                applied_revision: None,
                config_dir: dir.display().to_string(),
                config_state: "saved".into(),
                via_router: true,
            };
            db.set_environment(&env).unwrap();
            let applied = apply_in(&db, &id).unwrap();
            assert_eq!(configuration_state(&db, &applied).unwrap(), "applied");
            let name = match client {
                Client::ClaudeCode => "settings.json",
                Client::ClaudeDesktop => DESKTOP_CONFIG_FILE,
                Client::Codex => "config.toml",
                Client::GeminiCli => ".gemini/settings.json",
                Client::GrokBuild => unreachable!("写的是真实的 ~/.grok，单测不碰"),
                Client::Antigravity | Client::AntigravityIde => unreachable!("没有中转路径"),
            };
            let path = dir.join(name);
            let original = std::fs::read_to_string(&path).unwrap();
            let edited = if client == Client::Codex {
                format!("{original}\n[projects.\"C:/work\"]\ntrust_level = \"trusted\"\n")
            } else {
                let mut value: serde_json::Value = serde_json::from_str(&original).unwrap();
                value["preferences"] = serde_json::json!({"keep_me": true});
                value.to_string()
            };
            std::fs::write(&path, edited).unwrap();
            assert_eq!(configuration_state(&db, &applied).unwrap(), "external");
            let reapplied = apply_in(&db, &id).unwrap();
            assert_eq!(configuration_state(&db, &reapplied).unwrap(), "applied");
            let after = std::fs::read_to_string(&path).unwrap();
            assert!(after.contains(if client == Client::Codex {
                "trust_level"
            } else {
                "keep_me"
            }));
            if client == Client::GeminiCli {
                // Gemini CLI 的地址在 `.env` 里，`settings.json` 只选认证方式。
                assert!(after.contains("gemini-api-key"));
                let env_file = std::fs::read_to_string(dir.join(".gemini").join(".env")).unwrap();
                assert!(env_file.contains("GOOGLE_GEMINI_BASE_URL=http://127.0.0.1"));
                assert!(env_file.contains(crate::local_router::ROUTER_KEY));
            } else {
                assert!(after.contains("127.0.0.1"));
            }
            if client == Client::Codex {
                let auth = dir.join("auth.json");
                let saved = std::fs::read_to_string(&auth).unwrap();
                assert!(saved.contains(crate::local_router::ROUTER_KEY));
                std::fs::write(&auth, r#"{"tokens":{"access_token":"fixture-oauth"}}"#).unwrap();
                assert!(apply_in(&db, &id)
                    .unwrap_err()
                    .to_string()
                    .contains("OAuth"));
                assert_eq!(std::fs::read_to_string(&path).unwrap(), after);
            }
        }
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn manifest_keys_round_trip_and_unknown_ones_are_refused() {
        let env = Path::new("C:/state/environments/qb-router-gemini-cli");
        for (path, key) in [
            (env.join("settings.json"), "settings.json"),
            (env.join(".gemini").join(".env"), ".gemini/.env"),
            (
                env.join(".gemini").join("settings.json"),
                ".gemini/settings.json",
            ),
        ] {
            assert_eq!(manifest_key(env, &path), key);
            assert_eq!(manifest_path(env, key).unwrap(), path);
        }
        if let Some(home) = dirs::home_dir() {
            let grok = home.join(".grok").join("config.toml");
            assert_eq!(manifest_key(env, &grok), MANIFEST_GROK);
            assert_eq!(manifest_path(env, MANIFEST_GROK).unwrap(), grok);
        }
        // 库里写一个任意路径，不许拿它去读文件。
        for bad in [
            "../../secret.txt",
            "C:/Windows/win.ini",
            ".gemini/../x",
            "notes.txt",
        ] {
            assert!(manifest_path(env, bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn endpoints_do_not_repeat_protocol_prefix() {
        assert_eq!(
            endpoint("https://relay.test", "v1/messages").unwrap(),
            "https://relay.test/v1/messages"
        );
        assert_eq!(
            endpoint("https://relay.test/v1/", "v1/messages").unwrap(),
            "https://relay.test/v1/messages"
        );
        assert_eq!(
            endpoint("https://relay.test/prefix/v1", "models").unwrap(),
            "https://relay.test/prefix/v1/models"
        );
        assert!(endpoint("https://key@relay.test", "models").is_err());
    }
    #[test]
    fn environment_path_cannot_escape() {
        for id in ["..", "a/b", "C:\\x", ""] {
            assert!(crate::config_io::environment_dir(Path::new("root"), id).is_err());
        }
    }

    /// 桌面端直连档（阶段 4，使用者 2026-10-26 定的）：选了直连的线，桌面端那份配置里就是站点地址和**真 Key**；
    /// 没选就是本机路由和占位串。别的软件的配置不受它影响。
    #[test]
    fn the_desktop_config_carries_the_real_key_only_in_direct_mode() {
        let root = std::env::temp_dir().join(config_io::id());
        let db = Repository::open_in(&root).unwrap();
        db.put("providers", "p", &provider("http://127.0.0.1:15721"))
            .unwrap();
        let mut site = provider("https://fixture.invalid/v1");
        site.id = "site".into();
        db.put("providers", "site", &site).unwrap();
        db.set_credential(
            &crate::domain::Credential {
                id: "k".into(),
                provider_id: "site".into(),
                label: "k".into(),
                masked: "***".into(),
                available: true,
                revision: 1,
            },
            &crate::secret::seal("fixture-real-key").unwrap(),
        )
        .unwrap();
        let mut route = qb_station::station::route::Route::new(Client::ClaudeDesktop, "site", "g");
        route.credential_id = Some("k".into());
        db.put("station_routes", &route.id, &route).unwrap();

        let gateway = |db: &Repository| -> serde_json::Value {
            let edits = configuration_files(db, &env(Client::ClaudeDesktop, true)).unwrap();
            serde_json::from_slice(edits[0].body.as_deref().unwrap()).unwrap()
        };
        let routed = gateway(&db);
        assert_eq!(
            routed["inferenceGatewayApiKey"],
            crate::local_router::ROUTER_KEY
        );
        assert!(routed["inferenceGatewayBaseUrl"]
            .as_str()
            .unwrap()
            .starts_with("http://127.0.0.1:"));

        db.set_meta(crate::desktop_direct::META_KEY, &route.id)
            .unwrap();
        let direct = gateway(&db);
        assert_eq!(direct["inferenceGatewayApiKey"], "fixture-real-key");
        assert_eq!(direct["inferenceGatewayBaseUrl"], "https://fixture.invalid");
        // Claude Code 的中转环境照旧是占位串：直连只管桌面端。
        let code = configuration_files(&db, &env(Client::ClaudeCode, true)).unwrap();
        let text = String::from_utf8(code[0].body.clone().unwrap()).unwrap();
        assert!(!text.contains("fixture-real-key"), "{text}");

        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// 阶段 4：本机路由发布的聚合模型（库里记着的那份）写进 Claude Code 的 `/model` 和桌面端的模型条目；
    /// 聚合关了（记着的是空的）就把 Codex 那边自己的目录指针拿掉、目录文件删掉。
    #[test]
    fn published_aggregate_models_reach_the_client_configs() {
        let root = std::env::temp_dir().join(config_io::id());
        let db = Repository::open_in(&root).unwrap();
        db.put("providers", "p", &provider("http://127.0.0.1:15721"))
            .unwrap();
        let model = |id: &str| qb_station::router::AggregateModel {
            route_id: "gone".into(),
            id: id.into(),
            upstream: "glm-5".into(),
            display_name: "glm-5（站 · 组）".into(),
            one_m: false,
        };
        crate::aggregate_published::store(&db, Client::ClaudeCode, &[model("qbg-claude-a--glm-5")])
            .unwrap();
        crate::aggregate_published::store(
            &db,
            Client::ClaudeDesktop,
            &[model("claude-fable-qbg-123456")],
        )
        .unwrap();
        let json_of = |client: Client| -> serde_json::Value {
            let edits = configuration_files(&db, &env(client, true)).unwrap();
            serde_json::from_slice(edits[0].body.as_deref().unwrap()).unwrap()
        };
        let code = json_of(Client::ClaudeCode);
        assert_eq!(
            code["modelPicker"]["options"][0]["model"],
            "qbg-claude-a--glm-5"
        );
        assert_eq!(
            code["modelPicker"]["options"][0]["label"],
            "glm-5（站 · 组）"
        );
        let desktop = json_of(Client::ClaudeDesktop);
        assert_eq!(
            desktop["inferenceModels"][0]["name"],
            "claude-fable-qbg-123456"
        );
        assert_eq!(
            crate::aggregate_published::problem(&db, Client::ClaudeCode),
            None
        );

        // Codex：聚合空着，上一次留下的指针和目录要清掉。
        let dir = config_io::environment_dir(&db.root, "e").unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let catalog = dir.join(crate::relay::client_models::CODEX_CATALOG_FILE);
        std::fs::write(&catalog, "{}").unwrap();
        std::fs::write(
            dir.join("config.toml"),
            format!("model_catalog_json = {:?}\n", catalog.display().to_string()),
        )
        .unwrap();
        let edits = configuration_files(&db, &env(Client::Codex, true)).unwrap();
        let config = edits
            .iter()
            .find(|e| e.path.ends_with("config.toml"))
            .unwrap();
        let text = String::from_utf8(config.body.clone().unwrap()).unwrap();
        assert!(!text.contains("model_catalog_json"), "{text}");
        let gone = edits.iter().find(|e| e.path == catalog).unwrap();
        assert!(gone.body.is_none(), "目录文件删掉");

        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }
}
