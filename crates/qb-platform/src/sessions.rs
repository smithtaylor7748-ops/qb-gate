//! Session ownership and Windows process handles. A PID alone never authorizes termination.
use crate::{
    domain::*,
    error::{GateError, Result},
    repository::Repository,
};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Mutex, OnceLock},
};

struct Managed {
    session: Session,
    process: NativeProcess,
}
static SESSIONS: OnceLock<Mutex<BTreeMap<String, Managed>>> = OnceLock::new();
fn registry() -> &'static Mutex<BTreeMap<String, Managed>> {
    SESSIONS.get_or_init(Default::default)
}

fn environment_key(key: &str) -> String {
    #[cfg(windows)]
    return key.to_ascii_uppercase();
    #[cfg(not(windows))]
    key.to_owned()
}

pub fn sanitized_environment(
    inherited: impl IntoIterator<Item = (String, String)>,
    additions: Vec<(String, String)>,
) -> Vec<(String, String)> {
    const CONFLICTS: &[&str] = &[
        "CLAUDE_CONFIG_DIR",
        "CLAUDE_USER_DATA_DIR",
        "ELECTRON_RUN_AS_NODE",
        "CODEX_HOME",
        "CODEX_ELECTRON_USER_DATA_PATH",
        "CODEX_ELECTRON_AGENT_RUN_ID",
        "CODEX_AUTH_TOKEN",
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_BASE_URL",
        "ANTHROPIC_MODEL",
        "ANTHROPIC_SMALL_FAST_MODEL",
        "ANTHROPIC_DEFAULT_OPUS_MODEL",
        "ANTHROPIC_DEFAULT_SONNET_MODEL",
        "ANTHROPIC_DEFAULT_HAIKU_MODEL",
        "OPENAI_API_KEY",
        "CODEX_API_KEY",
        "OPENAI_BASE_URL",
        "OPENAI_ORG_ID",
        "OPENAI_PROJECT_ID",
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
        "CLAUDE_CODE_USE_FOUNDRY",
        "ANTHROPIC_CUSTOM_HEADERS",
        "OPENAI_CUSTOM_HEADERS",
        "CODEX_AUTH_JSON",
    ];
    let mut out: BTreeMap<String, (String, String)> = inherited
        .into_iter()
        .filter(|(k, _)| !CONFLICTS.contains(&k.to_ascii_uppercase().as_str()))
        // macOS 的 Claude Code 按这一项找钥匙串里的登录；它只能跟着所选槽位走（下面补上）。
        .filter(|(k, _)| {
            !(cfg!(target_os = "macos")
                && k.eq_ignore_ascii_case("CLAUDE_SECURESTORAGE_CONFIG_DIR"))
        })
        .map(|(k, v)| (environment_key(&k), (k, v)))
        .collect();
    #[cfg(target_os = "macos")]
    let secure_dir = additions
        .iter()
        .find(|(k, _)| k == "CLAUDE_CONFIG_DIR")
        .map(|(_, value)| value.clone());
    for (k, v) in additions {
        out.insert(environment_key(&k), (k, v));
    }
    #[cfg(target_os = "macos")]
    if let Some(dir) = secure_dir {
        out.insert(
            "CLAUDE_SECURESTORAGE_CONFIG_DIR".into(),
            ("CLAUDE_SECURESTORAGE_CONFIG_DIR".into(), dir),
        );
    }
    let env: Vec<_> = out.into_values().collect();
    #[cfg(target_os = "macos")]
    return crate::macos::environment_with_path(env);
    #[cfg(not(target_os = "macos"))]
    env
}

/// Surface official Windows setup separately from a successful process spawn.
/// Only diagnostic markers are read; sandbox secrets and ACLs are never modified.
pub fn codex_setup_notice(config_dir: &Path) -> Option<String> {
    let sandbox = config_dir.join(".sandbox");
    let error = std::fs::read(sandbox.join("setup_error.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
    if let Some(error) = error {
        let code = error
            .get("code")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        if code == "helper_sandbox_lock_failed" {
            return Some("Codex 已打开，但 Windows 沙箱目录权限初始化失败（helper_sandbox_lock_failed）。旧初始化标记可能阻止权限更新；需要备份标记后重新运行官方管理员初始化。具体步骤见中转站修复说明。".into());
        }
        return Some("Codex 已打开，但 Windows 沙箱初始化尚未完成。请在 Codex 的 Finish setup 中完成系统授权。".into());
    }
    if !sandbox.join("setup_marker.json").is_file() {
        return Some("Codex 已打开；独立中转环境首次运行可能显示 Finish Windows setup，请在该窗口完成系统授权。".into());
    }
    None
}

/// 起一个面板托管的会话。
///
/// `gated` 只回答一件事：**门禁判不过时要不要收掉它**（见
/// `LaunchTarget::stops_with_gate`）。它跟 Job Object 的
/// `KILL_ON_JOB_CLOSE` 无关 —— 那个对**所有**托管会话都要开。
///
/// 这两件事曾经共用同一个布尔值，代价是：不受门禁关停的会话
/// （中转，以及关掉开关的 Codex）拿到 `false` 就不设 KILL_ON_JOB_CLOSE，
/// 于是面板一退出，命名 Job 对象随最后一个句柄消失 —— 进程还在跑，
/// 面板却把它记成「已退出」，此后既停不掉它，切账户清场时还会把它
/// 当成官方进程一起杀掉。宁可跟着面板一起收，也不要一个面板说不清
/// 状态、又管不了的孤儿。
pub fn start(
    context: LaunchContext,
    exe: &Path,
    env: Vec<(String, String)>,
    gated: bool,
    revision: u32,
) -> Result<Session> {
    prepare(context, exe, env, gated, revision)?.start()
}

/// Own a suspended client/helper while the caller performs its final authorization.
/// Dropping this value stops the helper; no client has been resumed or registered yet.
pub struct PreparedSession {
    session: Session,
    process: NativeProcess,
}

pub fn prepare(
    context: LaunchContext,
    exe: &Path,
    env: Vec<(String, String)>,
    gated: bool,
    revision: u32,
) -> Result<PreparedSession> {
    let id = crate::config_io::id();
    let args = desktop_arguments(context.client, &env);
    let process = NativeProcess::create(
        exe,
        &args,
        &context.working_dir,
        &sanitized_environment(std::env::vars(), env),
        // 命令行客户端要一个看得见的窗口：Claude Code，以及阶段 4 的两档中转命令行（Gemini CLI、Grok Build）。
        matches!(
            context.client,
            Client::ClaudeCode | Client::GeminiCli | Client::GrokBuild
        ),
        // 托管会话一律绑定生命周期，与「收不收」无关。
        true,
        None,
        &id,
    )?;
    let session = Session {
        id: id.clone(),
        context,
        pid: process.pid,
        process_created: process.created,
        started_at: chrono::Utc::now().to_rfc3339(),
        state: "running".into(),
        gated,
        detail: "进程已登记".into(),
        config_revision: revision,
    };
    Ok(PreparedSession { session, process })
}

impl PreparedSession {
    pub fn start(self) -> Result<Session> {
        let Self {
            mut session,
            process,
        } = self;
        let id = session.id.clone();
        if let Err(e) = Repository::open().and_then(|db| db.put("sessions", &id, &session)) {
            let _ = process.stop();
            return Err(e);
        }
        if let Err(e) = process.resume() {
            let _ = process.stop();
            session.state = "failed".into();
            session.detail = e.to_string();
            let _ = Repository::open().and_then(|db| db.put("sessions", &id, &session));
            return Err(e);
        }
        // An Electron second-instance handoff or a crashing client is not a launch.
        std::thread::sleep(std::time::Duration::from_millis(900));
        if !process.running()? {
            session.state = "failed".into();
            session.detail = "客户端启动后立即退出，请检查客户端配置".into();
            Repository::open()?.put("sessions", &id, &session)?;
            return Err(GateError::Other(session.detail));
        }
        if cfg!(windows) && session.context.client == Client::Codex {
            if let Some(notice) = codex_setup_notice(Path::new(&session.context.config_dir)) {
                session.detail = notice;
                Repository::open()?.put("sessions", &session.id, &session)?;
            }
        }
        registry().lock().unwrap().insert(
            id,
            Managed {
                session: session.clone(),
                process,
            },
        );
        // 历史会话行不清理的话会一直涨，而 workspace_state 每次都全量回前端。
        // 正在跑和待核验的不会被删，见 Repository::prune_history。
        if let Err(e) = Repository::open().and_then(|db| db.prune_history()) {
            crate::audit::write(&format!("清理历史会话记录失败：{e}"));
        }
        Ok(session)
    }
}

/// 反重力 IDE 的用户数据目录（槽位）从编排层传到 [`desktop_arguments`] 用的 env 键。
///
/// 面板自己的名字，IDE 不认它 —— 它只是把目录搬到「按 client 给参数的那一处」的载体。
pub const ANTIGRAVITY_IDE_USER_DATA_ENV: &str = "QB_ANTIGRAVITY_IDE_USER_DATA_DIR";

/// Gemini CLI 的入口脚本（`…\@google\gemini-cli\bundle\gemini.js`）从编排层传到 [`desktop_arguments`] 用的 env 键
/// （阶段 4，Gemini CLI 的中转那一档）：可执行文件是 `node`，脚本是它的第一个参数。同上，CLI 不认这个名字。
pub const GEMINI_CLI_ENTRY_ENV: &str = "QB_GEMINI_CLI_ENTRY";

/// 起客户端时要多带的命令行参数。**只有这里给参数**，别在调用方另拼一份。
///
/// # Gemini CLI（阶段 4）
///
/// 起的是 `node <入口脚本>`：脚本路径由 [`GEMINI_CLI_ENTRY_ENV`] 带过来。
///
/// # Codex 桌面端
///
/// The Windows desktop's Chromium singleton is selected before JS reads env vars.
///
/// # 反重力 IDE：补一个调试端口（0.27.0）
///
/// 汉化引擎靠 Chrome DevTools 协议注入脚本，而 IDE 是 VS Code 分支 —— **默认不开调试端口**，
/// 也就没有 `DevToolsActivePort` 文件可读（Hub 不一样，它自己的 `main.js` 会补 `0`）。
/// 传 `0` 让 Chromium 自己挑一个空闲端口并写进它的用户数据目录，面板再从那个文件读回来；
/// 写死一个端口会在端口被占时静默失败。
///
/// 三件事顺带钉在这里：
///
/// - 这个端口**只绑回环**（Chromium 的行为），而且只对**面板起的**那一份生效 ——
///   使用者自己从开始菜单起的 IDE 没有端口，汉化引擎附不上去；
/// - 不给 Hub 传：它自己已经补过了，重复传是另一回事的开始；
/// - 使用者装了第三方汉化壳时 `launcher()` 起的是那层壳，壳**有可能不把这个参数传给里层**。
///   那种情况下端口文件不会出现 —— 界面上要说成一句可操作的话，不是静默。
pub fn desktop_arguments(client: Client, env: &[(String, String)]) -> Vec<String> {
    if client == Client::GeminiCli {
        return env
            .iter()
            .find(|(k, _)| k == GEMINI_CLI_ENTRY_ENV)
            .map(|(_, entry)| vec![entry.clone()])
            .unwrap_or_default();
    }
    if client == Client::AntigravityIde {
        // 0.30.0：有激活槽位时把它的用户数据目录交给 IDE（VS Code 标准开关）。
        // 目录由编排层放进 env 里带过来 —— 跟 Codex 的 `CODEX_ELECTRON_USER_DATA_PATH` 同一个搬法。
        let mut args = vec!["--remote-debugging-port=0".to_string()];
        if let Some((_, dir)) = env.iter().find(|(k, _)| k == ANTIGRAVITY_IDE_USER_DATA_ENV) {
            args.push(format!("--user-data-dir={dir}"));
        }
        return args;
    }
    if client != Client::Codex {
        return Vec::new();
    }
    env.iter()
        .find(|(key, _)| key == "CODEX_ELECTRON_USER_DATA_PATH")
        .map(|(_, path)| vec![format!("--user-data-dir={path}")])
        .unwrap_or_default()
}

pub fn list() -> Vec<Session> {
    registry()
        .lock()
        .unwrap()
        .values()
        .map(|m| m.session.clone())
        .collect()
}

pub fn refresh() -> Result<bool> {
    let db = Repository::open()?;
    let mut changed = false;
    for m in registry().lock().unwrap().values_mut() {
        if m.session.state == "running" && !m.process.running()? {
            changed = true;
            m.session.state = "exited".into();
            m.session.detail = "进程已退出".into();
            db.put("sessions", &m.session.id, &m.session)?;
        }
        if cfg!(windows)
            && m.session.state == "running"
            && m.session.context.client == Client::Codex
        {
            let detail = codex_setup_notice(Path::new(&m.session.context.config_dir))
                .unwrap_or_else(|| "进程已登记".into());
            if m.session.detail != detail {
                m.session.detail = detail;
                changed = true;
                db.put("sessions", &m.session.id, &m.session)?;
            }
        }
    }
    Ok(changed)
}

pub fn stop(id: &str) -> Result<()> {
    let mut all = registry().lock().unwrap();
    let m = all
        .get_mut(id)
        .ok_or_else(|| GateError::Other("此会话未登记，不能依据 PID 直接终止".into()))?;
    if m.session.state != "running" {
        return Ok(());
    }
    m.process.stop()?;
    m.session.state = "stopped".into();
    m.session.detail = "已核验进程身份并关闭会话进程树".into();
    Repository::open()?.put("sessions", id, &m.session)
}

// 原来这里有 `forget(id)`：放弃一条核验不了的会话记录（只删记录，不动进程），
// 给 `recover` 自愈不了的场面（PID 被高权限进程占着、`OpenProcess` 一直拒绝）留一条出路。
// 它的界面入口早就没了、命令 `session_forget` 一直没人调，2026-09-27 删掉 ——
// 这个缺口记在 `docs/KNOWN-ISSUES.zh-CN.md`。要加回来就连界面一起加。

pub fn ensure_verified(predicate: impl Fn(&Session) -> bool) -> Result<()> {
    let registry = registry().lock().unwrap();
    for s in Repository::open()?.list::<Session>("sessions")? {
        if predicate(&s)
            && (s.state == "unverified" || (s.state == "running" && !registry.contains_key(&s.id)))
        {
            return Err(GateError::Other(format!(
                "会话 {} 的进程身份尚未核验；请先关闭原客户端并重新检查会话",
                s.id
            )));
        }
    }
    Ok(())
}
pub fn stop_matching(predicate: impl Fn(&Session) -> bool) -> Result<Vec<String>> {
    let ids: Vec<String> = list()
        .into_iter()
        .filter(|s| s.state == "running" && predicate(s))
        .map(|s| s.id)
        .collect();
    let mut failures = Vec::new();
    for id in &ids {
        if let Err(e) = stop(id) {
            failures.push(format!("{id}: {e}"));
        }
    }
    if let Err(e) = ensure_verified(predicate) {
        failures.push(e.to_string());
    }
    if failures.is_empty() {
        Ok(ids)
    } else {
        Err(GateError::Other(failures.join("；")))
    }
}

pub fn owns_pid(pid: u32, kind: IdentityKind) -> bool {
    registry().lock().unwrap().values().any(|m| {
        m.session.context.identity_kind == kind
            && m.session.state == "running"
            && m.process.contains(pid)
    })
}
/// 两个进程创建时间（FILETIME）是不是同一次启动：**比到微秒**。
///
/// 一键关闭的枚举拿的是 `Win32_Process.CreationDate`，它只精确到微秒；
/// `GetProcessTimes` 精确到 100 纳秒（实测两者差 0–9 个 100 纳秒）。原来要求逐位相等，
/// 枚举那边只好另起一次 `Get-Process` 去取精确值 —— 进程正在退出、或者读不到时
/// 那一步拿到 0，执行时就报「缺少进程创建时间，拒绝仅凭 PID 终止」（2026-11-13）。
/// PID 被复用的新进程不可能跟原进程在同一微秒里创建，比到微秒足够认身份。
pub fn same_start(a: u64, b: u64) -> bool {
    a / 10 == b / 10
}

/// 进程此刻的身份。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessIdentity {
    /// 创建时间（FILETIME，精确值）。
    pub created: u64,
    /// 可执行文件的完整路径；读不出来是 `None`。
    pub image: Option<String>,
}

/// 按 PID 看一眼进程：还在就回它的身份，**已经退出（或正在被回收）回 `None`**。
///
/// 只要 `PROCESS_QUERY_LIMITED_INFORMATION`：以管理员身份跑的进程也能这样看。
#[cfg(windows)]
pub fn identify(pid: u32) -> Result<Option<ProcessIdentity>> {
    native::identify(pid)
}
/// macOS：创建时间是 `pbi_start` 换成的微秒数（跟 `macos::processes` 同一口径），
/// 僵尸进程算已经退出。
#[cfg(target_os = "macos")]
pub fn identify(pid: u32) -> Result<Option<ProcessIdentity>> {
    Ok(
        crate::macos::identify(pid)?.map(|(created, image)| ProcessIdentity {
            created,
            image: image.map(|p| p.display().to_string()),
        }),
    )
}
#[cfg(not(any(windows, target_os = "macos")))]
pub fn identify(_: u32) -> Result<Option<ProcessIdentity>> {
    Err(GateError::Other("需要 Windows".into()))
}

#[cfg(windows)]
pub fn creation_time(pid: u32) -> Result<u64> {
    native::creation_time(pid)
}
#[cfg(target_os = "macos")]
pub fn creation_time(pid: u32) -> Result<u64> {
    crate::macos::creation_time(pid)
}
/// 按 PID + 创建时间结束一个进程。见 [`terminate_verified_many`]。
pub fn terminate_verified(pid: u32, time: u64) -> Result<()> {
    terminate_verified_many(&[(pid, time)])
        .pop()
        .map(|(_, r)| r)
        .unwrap_or(Ok(()))
}

/// 一批进程：**先逐个下结束指令，再一起等它们退出**（共用一个期限）。
///
/// # 「已经不在了」不是失败（2026-11-13）
///
/// 一键关闭与 IP 锁关停都是先按会话收整棵进程树、再按证据补收剩下的。补收那一步扫到的，
/// 常常是**刚被收、还在退出**的进程：对它再调一次 `TerminateProcess`，Windows 回
/// 「拒绝访问」（`STATUS_PROCESS_IS_TERMINATING`），原来照单记成「没关掉」——
/// 界面上一排 `Access is denied. (0x80070005)`，看门狗再拿它重试到它自己退完。
/// 现在按「要的结果」判：
///
/// * 已经退出、PID 已经没了 → 成功；
/// * PID 被别的进程用了（创建时间对不上）→ 原进程已经不在，成功，**新进程一根指头不碰**；
/// * 结束指令发出去了（或它本来就在退出）→ 等它退；期限内没退完也算成功 ——
///   正在退出的进程不会再回到用户态执行任何代码，只是 Windows 回收得慢（多半卡在驱动 I/O）；
/// * 连结束权限都拿不到（多半是以管理员身份运行）→ 也先等一等（正在退出的进程有时也这样），
///   到期还活着才算失败，并说清原因。
pub fn terminate_verified_many(targets: &[(u32, u64)]) -> Vec<(u32, Result<()>)> {
    #[cfg(windows)]
    {
        native::terminate_verified_many(targets, KILL_WAIT)
    }
    // macOS 同一套判法：已经不在 / 僵尸 / PID 换主 / ESRCH 都算收完；
    // 先 SIGTERM 一批、等 1 秒、SIGKILL 剩下的。见 `macos::terminate_verified_many`。
    #[cfg(target_os = "macos")]
    {
        crate::macos::terminate_verified_many(targets, KILL_WAIT)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        targets
            .iter()
            .map(|(pid, _)| (*pid, Err(GateError::Other("需要 Windows".into()))))
            .collect()
    }
}

/// 一批结束指令发完之后，最多等这么久看它们退出。
#[cfg(any(windows, target_os = "macos"))]
const KILL_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

#[cfg(not(any(windows, target_os = "macos")))]
pub fn creation_time(_: u32) -> Result<u64> {
    Err(GateError::Other("需要 Windows".into()))
}

pub fn recover() -> Result<()> {
    let db = Repository::open()?;
    for mut s in db.list::<Session>("sessions")? {
        if !["running", "unverified"].contains(&s.state.as_str())
            || registry().lock().unwrap().contains_key(&s.id)
        {
            continue;
        }
        match NativeProcess::reopen(s.pid, s.process_created, &s.id) {
            Ok(Some(process)) => {
                s.state = "running".into();
                s.detail = "已核验并恢复会话作业".into();
                db.put("sessions", &s.id, &s)?;
                registry().lock().unwrap().insert(
                    s.id.clone(),
                    Managed {
                        session: s,
                        process,
                    },
                );
            }
            Ok(None) => {
                s.state = "exited".into();
                s.detail = "面板恢复时原进程已退出".into();
                db.put("sessions", &s.id, &s)?;
            }
            Err(e) => {
                s.state = "unverified".into();
                s.detail = e.to_string();
                db.put("sessions", &s.id, &s)?;
            }
        }
    }
    Ok(())
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct ProgramRecord {
    pub id: String,
    pub pid: u32,
    pub created: u64,
}
pub struct OwnedProgram {
    pub record: ProgramRecord,
    process: NativeProcess,
}
impl OwnedProgram {
    pub fn launch(
        exe: &Path,
        args: &[String],
        cwd: &Path,
        env: Vec<(String, String)>,
    ) -> Result<Self> {
        Self::launch_inner(exe, args, cwd, env, None)
    }
    /// 同 [`Self::launch`]（没有窗口、随面板退出一起收），另把它的 stdout / stderr **追加**进 `log`
    /// （2026-09-29，酒馆的控制台）。
    ///
    /// 原来酒馆是 `CREATE_NO_WINDOW` 起的，而它的输出没有接到任何地方 —— 报错文案叫人「到它自己的窗口看」，
    /// 可那个窗口从来不存在。现在输出进这个文件，面板读它。
    ///
    /// ⛔ 句柄只交这两个：用 `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` 把继承范围收窄到 stdin（`NUL`）与日志，
    /// 面板自己别的可继承句柄一个都不跟过去。文件用追加方式打开（`FILE_APPEND_DATA`），
    /// stdout 与 stderr 共用同一个句柄，两路输出按写入的先后落进同一个文件。
    pub fn launch_logged(
        exe: &Path,
        args: &[String],
        cwd: &Path,
        env: Vec<(String, String)>,
        log: &Path,
    ) -> Result<Self> {
        Self::launch_inner(exe, args, cwd, env, Some(log))
    }
    fn launch_inner(
        exe: &Path,
        args: &[String],
        cwd: &Path,
        env: Vec<(String, String)>,
        log: Option<&Path>,
    ) -> Result<Self> {
        let id = crate::config_io::id();
        let process = NativeProcess::create(
            exe,
            args,
            &cwd.display().to_string(),
            &sanitized_environment(std::env::vars(), env),
            false,
            true,
            log,
            &id,
        )?;
        if let Err(e) = process.resume() {
            let _ = process.stop();
            return Err(e);
        }
        Ok(Self {
            record: ProgramRecord {
                id,
                pid: process.pid,
                created: process.created,
            },
            process,
        })
    }
    /// 起一个**独立于面板生命周期**、带自己控制台窗口的程序。
    ///
    /// 跟 [`Self::launch`] 的两点差别都是刻意的：
    ///
    /// * **不设 `KILL_ON_JOB_CLOSE`**：面板退出它照跑。给会**改写外部配置、
    ///   退出时要自己恢复**的程序用（Codex 出站插件 `ccodex-sleep-state` 接管的是
    ///   使用者真实的 `~/.codex`，被面板顺手杀掉就把 Codex 留在一个指向死服务的
    ///   配置上）。代价是面板重启后认不出它（命名 Job 随面板消失），只能报
    ///   「端口被占、不是本面板起的」，让使用者去它自己的窗口按 Ctrl+C。
    /// * **`CREATE_NEW_CONSOLE`**：给它一个看得见的窗口，跟它自己的 `start.cmd`
    ///   一样 —— 使用者能看到日志、能 Ctrl+C 让它走自己的恢复流程。
    pub fn launch_detached_console(
        exe: &Path,
        args: &[String],
        cwd: &Path,
        env: Vec<(String, String)>,
    ) -> Result<Self> {
        let id = crate::config_io::id();
        let process = NativeProcess::create(
            exe,
            args,
            &cwd.display().to_string(),
            &sanitized_environment(std::env::vars(), env),
            true,
            false,
            None,
            &id,
        )?;
        if let Err(e) = process.resume() {
            let _ = process.stop();
            return Err(e);
        }
        Ok(Self {
            record: ProgramRecord {
                id,
                pid: process.pid,
                created: process.created,
            },
            process,
        })
    }
    pub fn reopen(record: ProgramRecord) -> Result<Option<Self>> {
        Ok(
            NativeProcess::reopen(record.pid, record.created, &record.id)?
                .map(|process| Self { record, process }),
        )
    }
    pub fn running(&self) -> Result<bool> {
        self.process.running()
    }
    pub fn stop(&self) -> Result<()> {
        self.process.stop()
    }
}
/// ⛔ **不许把 shell 本身当成 `exe` 交给这条路。**
///
/// [`quote_argument`] 给**每一个**参数都套引号 —— 对普通程序这是对的（Windows 的 CRT
/// 按这套规则反解析），但 `cmd.exe` / `powershell.exe` **自己解析命令行、而且不先脱引号**，
/// 于是 `"/c"` / `"/k"` / `"-File"` 不再是开关。
///
/// 0.26.0–0.28.0 的 `gemini_cli_install` 就这么写的：
///
/// ```text
/// "C:\Windows\System32\cmd.exe" "/k" "npm install -g @google/gemini-cli && …"
/// ```
///
/// `cmd` 把后面那一整串当命令名去找，报 `is not recognized`，而 `/k` 让窗口留在原地 ——
/// 使用者看到的是「弹出了一个命令窗口，什么都没装」，面板这边**一点错都没报**。
///
/// 要跑 shell 有两条现成的路，都别绕开：
///
/// * 要等它、要进度 → `qb_install::install::winget::run_streaming("cmd", &["/c", …])`
///   （每个参数一个 argv，隐藏窗口，逐行回显）；
/// * 要给使用者一个看得见的窗口 → 把脚本写成 `.cmd` / `.bat` 文件，把**那个文件**
///   当成 `exe` 传进来（走本函数的 batch 分支，开关由我们自己拼、不经过 `quote_argument`）。
#[cfg(any(windows, test))]
fn reject_shell_entrypoint(exe: &str, args: &[String]) -> Result<()> {
    let name = exe
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(exe)
        .to_ascii_lowercase();
    let is_shell = matches!(
        name.as_str(),
        "cmd" | "cmd.exe" | "powershell" | "powershell.exe" | "pwsh" | "pwsh.exe"
    );
    // 没有参数就没有开关可毁（`cmd.exe` 单独起一个交互窗口是合法用法）。
    if is_shell && !args.is_empty() {
        return Err(GateError::Other(format!(
            "不能把 {name} 直接当成启动目标：这条路会给每个参数加引号，\
             /c、/k、-File 这些开关会被 shell 当成普通字符串，命令根本不会执行。\
             要等它就用 winget::run_streaming，要给窗口就先写成 .cmd 文件再起那个文件。"
        )));
    }
    Ok(())
}

#[cfg(any(windows, test))]
fn quote_argument(arg: &str) -> String {
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in arg.chars() {
        if c == '\\' {
            slashes += 1;
            continue;
        }
        if c == '"' {
            out.push_str(&"\\".repeat(slashes * 2 + 1));
        } else {
            out.push_str(&"\\".repeat(slashes));
        }
        slashes = 0;
        out.push(c);
    }
    out.push_str(&"\\".repeat(slashes * 2));
    out.push('"');
    out
}

#[cfg(windows)]
mod native {
    use super::*;
    use windows::{
        core::{PCWSTR, PWSTR},
        Win32::{
            Foundation::{CloseHandle, FILETIME, HANDLE, WAIT_OBJECT_0},
            System::{JobObjects::*, Threading::*},
        },
    };
    pub struct NativeProcess {
        process: isize,
        thread: isize,
        job: isize,
        pub pid: u32,
        pub created: u64,
    }
    fn handle(raw: isize) -> HANDLE {
        HANDLE(raw as *mut core::ffi::c_void)
    }
    fn err(e: windows::core::Error) -> GateError {
        GateError::Other(format!("会话进程操作失败：{e}"))
    }
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }
    /// `OwnedProgram::launch_logged` 的两个句柄：stdin 接 `NUL`，stdout / stderr 追加进日志文件。
    ///
    /// 我们手里这两份在 `spawn` 之后随 `Redirect` 一起关掉；子进程拿的是继承过去的副本。
    struct Redirect {
        stdin: std::fs::File,
        log: std::fs::File,
    }
    impl Redirect {
        fn open(path: &Path) -> Result<Self> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let log = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .map_err(|e| GateError::Other(format!("打不开日志文件 {}：{e}", path.display())))?;
            let stdin = std::fs::File::open("NUL")
                .map_err(|e| GateError::Other(format!("打不开 NUL：{e}")))?;
            Ok(Self { stdin, log })
        }
        /// ⛔ 继承只放这两个句柄（`PROC_THREAD_ATTRIBUTE_HANDLE_LIST`）：`bInheritHandles` 一开，
        /// 不收窄的话面板进程里任何一个可继承的句柄都会跟进子进程。
        unsafe fn spawn(
            &self,
            application: PCWSTR,
            command: PWSTR,
            flags: PROCESS_CREATION_FLAGS,
            block: &[u16],
            cwd: PCWSTR,
            pi: &mut PROCESS_INFORMATION,
        ) -> windows::core::Result<()> {
            use std::os::windows::io::AsRawHandle;
            use windows::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
            let stdin = HANDLE(self.stdin.as_raw_handle());
            let log = HANDLE(self.log.as_raw_handle());
            for h in [stdin, log] {
                SetHandleInformation(h, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)?;
            }
            let mut size = 0usize;
            // 第一次调用只问要多大，按约定返回「缓冲区不够」。
            let _ = InitializeProcThreadAttributeList(
                LPPROC_THREAD_ATTRIBUTE_LIST(std::ptr::null_mut()),
                1,
                0,
                &mut size,
            );
            // 按指针宽度对齐。
            let mut buf = vec![0usize; size.div_ceil(std::mem::size_of::<usize>()).max(1)];
            let list = LPPROC_THREAD_ATTRIBUTE_LIST(buf.as_mut_ptr() as *mut _);
            InitializeProcThreadAttributeList(list, 1, 0, &mut size)?;
            // 属性里存的是这个数组的地址，它要活到 `DeleteProcThreadAttributeList` 之后。
            let handles = [stdin, log];
            let result = (|| {
                UpdateProcThreadAttribute(
                    list,
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                    Some(handles.as_ptr() as *const _),
                    std::mem::size_of_val(&handles),
                    None,
                    None,
                )?;
                let mut si = STARTUPINFOEXW::default();
                si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
                si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
                si.StartupInfo.hStdInput = stdin;
                si.StartupInfo.hStdOutput = log;
                si.StartupInfo.hStdError = log;
                si.lpAttributeList = list;
                CreateProcessW(
                    application,
                    command,
                    None,
                    None,
                    true,
                    flags | EXTENDED_STARTUPINFO_PRESENT,
                    Some(block.as_ptr() as *const _),
                    cwd,
                    &si.StartupInfo,
                    pi,
                )
            })();
            DeleteProcThreadAttributeList(list);
            drop(buf);
            result
        }
    }
    fn created(h: HANDLE) -> Result<u64> {
        let (mut c, mut e, mut k, mut u) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        unsafe {
            GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u).map_err(err)?;
        }
        Ok(((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64)
    }
    impl NativeProcess {
        #[allow(clippy::too_many_arguments)]
        pub fn create(
            exe: &Path,
            args: &[String],
            cwd: &str,
            env: &[(String, String)],
            console: bool,
            // kill_on_close：面板退出时把这棵进程树一起收掉
            // （`KILL_ON_JOB_CLOSE`）。**跟 IP 门禁无关**，见 `start` 的说明。
            kill_on_close: bool,
            // 给了就把 stdout / stderr 追加进这个文件、stdin 接 `NUL`（`OwnedProgram::launch_logged`）。
            output: Option<&Path>,
            id: &str,
        ) -> Result<Self> {
            let exe = exe.to_string_lossy();
            // Batch entrypoints need cmd, but the executable path is a quoted argument and delayed expansion is off.
            let batch = exe.to_ascii_lowercase().ends_with(".cmd")
                || exe.to_ascii_lowercase().ends_with(".bat");
            super::reject_shell_entrypoint(&exe, args)?;
            if exe.contains(['"', '\r', '\n', '%', '!']) {
                return Err(GateError::Other(
                    "启动路径含不支持的命令字符，请使用托管安装".into(),
                ));
            }
            let application = if batch {
                std::env::var("COMSPEC").unwrap_or_else(|_| "C:\\Windows\\System32\\cmd.exe".into())
            } else {
                exe.to_string()
            };
            if batch
                && args
                    .iter()
                    .any(|a| a.contains(['%', '!', '&', '|', '<', '>', '^', '"', '\r', '\n']))
            {
                return Err(GateError::Other("批处理参数含不支持的命令字符".into()));
            }
            let args = args
                .iter()
                .map(|a| quote_argument(a))
                .collect::<Vec<_>>()
                .join(" ");
            let command = if batch {
                format!("\"{application}\" /D /V:OFF /S /C \"\"{exe}\" {args}\"")
            } else {
                format!("\"{exe}\" {args}")
            };
            let application = wide(&application);
            let mut command = wide(&command);
            let cwd = wide(cwd);
            let mut block: Vec<u16> = Vec::new();
            for (k, v) in env {
                if k.contains(['=', '\0']) || v.contains('\0') {
                    continue;
                }
                block.extend(wide(&format!("{k}={v}")));
            }
            block.push(0);
            let job_name = wide(&format!("Local\\QB-Gate-{id}"));
            unsafe {
                let job = CreateJobObjectW(None, PCWSTR(job_name.as_ptr())).map_err(err)?;
                if kill_on_close {
                    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                    if let Err(e) = SetInformationJobObject(
                        job,
                        JobObjectExtendedLimitInformation,
                        &info as *const _ as *const _,
                        std::mem::size_of_val(&info) as u32,
                    ) {
                        let _ = CloseHandle(job);
                        return Err(err(e));
                    }
                }
                let mut pi = PROCESS_INFORMATION::default();
                let flags = CREATE_SUSPENDED
                    | CREATE_UNICODE_ENVIRONMENT
                    | if console {
                        CREATE_NEW_CONSOLE
                    } else {
                        CREATE_NO_WINDOW
                    };
                let spawned = match output {
                    None => {
                        let si = STARTUPINFOW {
                            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
                            ..Default::default()
                        };
                        CreateProcessW(
                            PCWSTR(application.as_ptr()),
                            PWSTR(command.as_mut_ptr()),
                            None,
                            None,
                            false,
                            flags,
                            Some(block.as_ptr() as *const _),
                            PCWSTR(cwd.as_ptr()),
                            &si,
                            &mut pi,
                        )
                    }
                    Some(path) => match Redirect::open(path) {
                        Ok(r) => r.spawn(
                            PCWSTR(application.as_ptr()),
                            PWSTR(command.as_mut_ptr()),
                            flags,
                            &block,
                            PCWSTR(cwd.as_ptr()),
                            &mut pi,
                        ),
                        Err(e) => {
                            let _ = CloseHandle(job);
                            return Err(e);
                        }
                    },
                };
                if let Err(e) = spawned {
                    let _ = CloseHandle(job);
                    return Err(err(e));
                }
                let result = (|| -> Result<Self> {
                    AssignProcessToJobObject(job, pi.hProcess).map_err(err)?;
                    Ok(Self {
                        process: pi.hProcess.0 as isize,
                        thread: pi.hThread.0 as isize,
                        job: job.0 as isize,
                        pid: pi.dwProcessId,
                        created: created(pi.hProcess)?,
                    })
                })();
                if result.is_err() {
                    let _ = TerminateProcess(pi.hProcess, 1);
                    let _ = CloseHandle(pi.hThread);
                    let _ = CloseHandle(pi.hProcess);
                    let _ = CloseHandle(job);
                }
                result
            }
        }
        pub fn contains(&self, pid: u32) -> bool {
            unsafe {
                let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                    return false;
                };
                let mut member = windows::Win32::Foundation::BOOL(0);
                let ok =
                    IsProcessInJob(p, handle(self.job), &mut member).is_ok() && member.as_bool();
                let _ = CloseHandle(p);
                ok
            }
        }
        pub fn resume(&self) -> Result<()> {
            unsafe {
                if self.thread != 0 && ResumeThread(handle(self.thread)) == u32::MAX {
                    return Err(err(windows::core::Error::from_win32()));
                }
            }
            Ok(())
        }
        pub fn running(&self) -> Result<bool> {
            unsafe {
                let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
                QueryInformationJobObject(
                    handle(self.job),
                    JobObjectBasicAccountingInformation,
                    &mut info as *mut _ as *mut _,
                    std::mem::size_of_val(&info) as u32,
                    None,
                )
                .map_err(err)?;
                Ok(info.ActiveProcesses > 0)
            }
        }
        pub fn stop(&self) -> Result<()> {
            unsafe {
                // Retained process/job handles cannot be redirected by PID reuse.
                if self.process != 0 && created(handle(self.process))? != self.created {
                    return Err(GateError::Other("进程身份已改变，停止操作被阻断".into()));
                }
                TerminateJobObject(handle(self.job), 1).map_err(err)?;
            }
            // 结束指令已经发给作业里的每一个进程，回收要一点时间（Electron 一棵树十几个进程）。
            // 每秒补发一次：赶在第一次指令前后刚被拉起来的子进程也收进去。
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
            let mut resend = std::time::Instant::now() + std::time::Duration::from_secs(1);
            loop {
                if !self.running()? {
                    return Ok(());
                }
                let now = std::time::Instant::now();
                if now >= deadline {
                    break;
                }
                if now >= resend {
                    unsafe {
                        let _ = TerminateJobObject(handle(self.job), 1);
                    }
                    resend = now + std::time::Duration::from_secs(1);
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(GateError::Other(
                "会话进程树退出超时：结束指令已经发出，Windows 还没回收完".into(),
            ))
        }
        pub fn reopen(pid: u32, time: u64, id: &str) -> Result<Option<Self>> {
            unsafe {
                let name = wide(&format!("Local\\QB-Gate-{id}"));
                let job = match OpenJobObjectW(0x0004 | 0x0008, false, PCWSTR(name.as_ptr())) {
                    Ok(j) => Some(j),
                    Err(e) if e.code().0 as u32 == 0x80070002 => None,
                    Err(e) => return Err(err(e)),
                };
                let process = match OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                    false,
                    pid,
                ) {
                    Ok(p) => Some(p),
                    Err(e) if e.code().0 as u32 == 0x80070057 => None,
                    Err(e) => {
                        if let Some(j) = job {
                            let _ = CloseHandle(j);
                        }
                        return Err(err(e));
                    }
                };
                let mut root = 0;
                if let Some(p) = process {
                    let actual = match created(p) {
                        Ok(v) => v,
                        Err(e) => {
                            let _ = CloseHandle(p);
                            if let Some(j) = job {
                                let _ = CloseHandle(j);
                            }
                            return Err(e);
                        }
                    };
                    if actual == time && WaitForSingleObject(p, 0) != WAIT_OBJECT_0 {
                        let mut member = windows::Win32::Foundation::BOOL(0);
                        if !job.is_some_and(|j| {
                            IsProcessInJob(p, j, &mut member).is_ok() && member.as_bool()
                        }) {
                            let _ = CloseHandle(p);
                            if let Some(j) = job {
                                let _ = CloseHandle(j);
                            }
                            return Err(GateError::Other(
                                "原进程仍在运行，但无法核验会话作业".into(),
                            ));
                        }
                        root = p.0 as isize;
                    } else {
                        let _ = CloseHandle(p);
                    }
                }
                let Some(job) = job else { return Ok(None) };
                let owned = Self {
                    process: root,
                    thread: 0,
                    job: job.0 as isize,
                    pid,
                    created: time,
                };
                // A launcher can exit while its children remain. The retained named job is
                // still the ownership evidence; a reused root PID is never terminated.
                if owned.running()? {
                    Ok(Some(owned))
                } else {
                    Ok(None)
                }
            }
        }
    }
    pub fn creation_time(pid: u32) -> Result<u64> {
        unsafe {
            let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).map_err(err)?;
            let time = created(p);
            let _ = CloseHandle(p);
            time
        }
    }
    /// `OpenProcess` 对已经不存在的 PID 回 `ERROR_INVALID_PARAMETER`。
    fn is_gone(e: &windows::core::Error) -> bool {
        e.code().0 as u32 == 0x80070057
    }
    fn is_denied(e: &windows::core::Error) -> bool {
        e.code().0 as u32 == 0x80070005
    }
    fn image_path(p: HANDLE) -> Option<String> {
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        unsafe {
            QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
                .ok()?;
        }
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
    pub fn identify(pid: u32) -> Result<Option<ProcessIdentity>> {
        unsafe {
            let p = match OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                false,
                pid,
            ) {
                Ok(p) => p,
                Err(e) if is_gone(&e) => return Ok(None),
                Err(e) => return Err(err(e)),
            };
            let result = (|| -> Result<Option<ProcessIdentity>> {
                if WaitForSingleObject(p, 0) == WAIT_OBJECT_0 {
                    return Ok(None);
                }
                Ok(Some(ProcessIdentity {
                    created: created(p)?,
                    image: image_path(p),
                }))
            })();
            let _ = CloseHandle(p);
            result
        }
    }

    /// 一个目标走到哪一步了。
    enum Kill {
        /// 已经有结论。
        Done(Result<()>),
        /// 句柄在手，等它退出。`issued` = 结束指令已经发出（或它本来就在退出）。
        Waiting {
            handle: HANDLE,
            issued: bool,
            denied: String,
        },
    }

    fn denied_message(e: &str) -> String {
        format!(
            "Windows 拒绝面板结束这个进程（{e}）：它多半是以管理员身份运行的。\
             请在它自己的窗口里退出，或以管理员身份运行面板后再试"
        )
    }

    /// 第一步：认身份、下结束指令。不在这里等。
    fn begin_kill(pid: u32, time: u64) -> Kill {
        if time == 0 {
            return Kill::Done(Err(GateError::Other(
                "缺少进程创建时间，拒绝仅凭 PID 终止".into(),
            )));
        }
        unsafe {
            let (p, can_terminate, denied) = match OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE,
                false,
                pid,
            ) {
                Ok(p) => (p, true, String::new()),
                Err(e) if is_gone(&e) => return Kill::Done(Ok(())),
                // 拿不到结束权限：先只要「看」和「等」的权限 —— 正在退出的进程也可能这样回。
                Err(first) => match OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                    false,
                    pid,
                ) {
                    Ok(p) => (p, false, first.to_string()),
                    Err(e) if is_gone(&e) => return Kill::Done(Ok(())),
                    Err(_) => {
                        return Kill::Done(Err(GateError::Other(denied_message(
                            &first.to_string(),
                        ))))
                    }
                },
            };
            let close = |r: Result<()>| {
                let _ = CloseHandle(p);
                Kill::Done(r)
            };
            match created(p) {
                // 原进程已经不在，这个 PID 现在是别人的：不碰它，原目标算收完了。
                Ok(c) if !same_start(c, time) => return close(Ok(())),
                Ok(_) => {}
                Err(e) => return close(Err(e)),
            }
            if WaitForSingleObject(p, 0) == WAIT_OBJECT_0 {
                return close(Ok(()));
            }
            if !can_terminate {
                return Kill::Waiting {
                    handle: p,
                    issued: false,
                    denied,
                };
            }
            match TerminateProcess(p, 1) {
                Ok(()) => Kill::Waiting {
                    handle: p,
                    issued: true,
                    denied,
                },
                // 它已经在退出了：对正在退出的进程再结束一次，Windows 回的就是「拒绝访问」
                // （STATUS_PROCESS_IS_TERMINATING）。句柄是带结束权限开出来的，不会是权限不够。
                Err(e) if is_denied(&e) => Kill::Waiting {
                    handle: p,
                    issued: true,
                    denied,
                },
                Err(e) => close(Err(err(e))),
            }
        }
    }

    pub fn terminate_verified_many(
        targets: &[(u32, u64)],
        wait: std::time::Duration,
    ) -> Vec<(u32, Result<()>)> {
        let mut states: Vec<(u32, Kill)> = targets
            .iter()
            .map(|&(pid, time)| (pid, begin_kill(pid, time)))
            .collect();
        let deadline = std::time::Instant::now() + wait;
        loop {
            let mut waiting = false;
            for (_, state) in states.iter_mut() {
                if let Kill::Waiting { handle, .. } = state {
                    if unsafe { WaitForSingleObject(*handle, 0) } == WAIT_OBJECT_0 {
                        unsafe {
                            let _ = CloseHandle(*handle);
                        }
                        *state = Kill::Done(Ok(()));
                    } else {
                        waiting = true;
                    }
                }
            }
            if !waiting || std::time::Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let mut slow = Vec::new();
        let out = states
            .into_iter()
            .map(|(pid, state)| {
                let result = match state {
                    Kill::Done(r) => r,
                    Kill::Waiting {
                        handle,
                        issued,
                        denied,
                    } => {
                        unsafe {
                            let _ = CloseHandle(handle);
                        }
                        if issued {
                            slow.push(pid.to_string());
                            Ok(())
                        } else {
                            Err(GateError::Other(denied_message(&denied)))
                        }
                    }
                };
                (pid, result)
            })
            .collect();
        if !slow.is_empty() {
            crate::audit::write(&format!(
                "已向 PID {} 发出结束指令，{} 秒内 Windows 还没回收完（正在退出的进程不会再执行任何代码）",
                slow.join("、"),
                wait.as_secs()
            ));
        }
        out
    }
    impl Drop for NativeProcess {
        fn drop(&mut self) {
            unsafe {
                for h in [self.thread, self.process, self.job] {
                    if h != 0 {
                        let _ = CloseHandle(handle(h));
                    }
                }
            }
        }
    }
}
#[cfg(target_os = "macos")]
use crate::macos::NativeProcess;
#[cfg(windows)]
use native::NativeProcess;

#[cfg(not(any(windows, target_os = "macos")))]
struct NativeProcess {
    pid: u32,
    created: u64,
}
#[cfg(not(any(windows, target_os = "macos")))]
impl NativeProcess {
    #[allow(clippy::too_many_arguments)]
    fn create(
        _: &Path,
        _: &[String],
        _: &str,
        _: &[(String, String)],
        _: bool,
        _: bool,
        _: Option<&Path>,
        _: &str,
    ) -> Result<Self> {
        Err(GateError::Other("会话管理需要 Windows".into()))
    }
    fn contains(&self, _: u32) -> bool {
        false
    }
    fn resume(&self) -> Result<()> {
        Ok(())
    }
    fn running(&self) -> Result<bool> {
        Ok(false)
    }
    fn stop(&self) -> Result<()> {
        Ok(())
    }
    fn reopen(_: u32, _: u64, _: &str) -> Result<Option<Self>> {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 枚举拿到的创建时间（`Win32_Process.CreationDate`）只到微秒，`GetProcessTimes` 到 100 纳秒：
    /// 两边要认成同一次启动，而早一微秒、晚一微秒的就不是（2026-11-13 本机实测差 0–9 个 100 纳秒）。
    #[test]
    fn creation_times_match_to_the_microsecond() {
        let exact = 134_390_631_015_106_837u64;
        let from_cim = 134_390_631_015_106_830u64;
        assert!(same_start(exact, from_cim));
        assert!(same_start(exact, exact));
        assert!(!same_start(exact, from_cim - 1));
        assert!(!same_start(exact, from_cim + 10));
    }

    #[test]
    fn codex_setup_is_not_misreported_as_relay_authentication() {
        let root = std::env::temp_dir().join(crate::config_io::id());
        std::fs::create_dir_all(root.join(".sandbox")).unwrap();
        assert!(codex_setup_notice(&root).unwrap().contains("首次"));
        std::fs::write(root.join(".sandbox/setup_marker.json"), "{}").unwrap();
        assert!(codex_setup_notice(&root).is_none());
        std::fs::write(
            root.join(".sandbox/setup_error.json"),
            r#"{"code":"helper_sandbox_lock_failed"}"#,
        )
        .unwrap();
        assert!(codex_setup_notice(&root)
            .unwrap()
            .contains("helper_sandbox_lock_failed"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn windows_arguments_preserve_spaces_quotes_and_trailing_slashes() {
        assert_eq!(quote_argument(""), "\"\"");
        assert_eq!(quote_argument("two words"), "\"two words\"");
        assert_eq!(quote_argument("a\"b"), "\"a\\\"b\"");
        assert_eq!(quote_argument("C:\\folder\\"), "\"C:\\folder\\\\\"");
    }
    #[test]
    fn mixed_case_inherited_credentials_are_removed_without_mutating_parent() {
        let inherited = vec![
            // Windows 上照旧用混写的 `Path`；macOS 会给子进程补系统 PATH，用大写的同名键。
            if cfg!(windows) {
                ("Path".into(), "bin".into())
            } else {
                ("PATH".into(), "/usr/bin".into())
            },
            ("OpenAi_Api_Key".into(), "official".into()),
            ("CLAUDE_CONFIG_DIR".into(), "old".into()),
            (
                "CODEX_ELECTRON_USER_DATA_PATH".into(),
                "official-desktop".into(),
            ),
            ("CODEX_ELECTRON_AGENT_RUN_ID".into(), "parent-agent".into()),
            ("ELECTRON_RUN_AS_NODE".into(), "1".into()),
        ];
        let result = sanitized_environment(
            inherited.clone(),
            vec![("OPENAI_API_KEY".into(), "relay".into())],
        );
        assert_eq!(inherited[1].1, "official");
        assert_eq!(result.len(), 2);
        assert!(result
            .iter()
            .any(|(k, v)| k == "OPENAI_API_KEY" && v == "relay"));
        assert!(!result.iter().any(|(k, _)| k == "CLAUDE_CONFIG_DIR"));
    }

    #[cfg(unix)]
    #[test]
    fn unix_environment_names_keep_their_distinct_case() {
        let result = sanitized_environment(
            vec![
                ("PATH".into(), "/original/bin".into()),
                ("Path".into(), "unrelated".into()),
                ("OPENAI_API_KEY".into(), "inherited-secret".into()),
            ],
            vec![("PATH".into(), "/selected/bin".into())],
        );
        assert!(result.iter().any(|(k, v)| k == "Path" && v == "unrelated"));
        let path = result.iter().find(|(k, _)| k == "PATH").unwrap();
        assert_eq!(
            std::env::split_paths(&path.1).next().unwrap(),
            Path::new("/selected/bin")
        );
        assert!(!result
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("OPENAI_API_KEY")));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_secure_storage_follows_the_selected_claude_slot() {
        let result = sanitized_environment(
            vec![(
                "CLAUDE_SECURESTORAGE_CONFIG_DIR".into(),
                "/other-slot".into(),
            )],
            vec![("CLAUDE_CONFIG_DIR".into(), "/selected-slot".into())],
        );
        assert!(result.iter().any(|(key, value)| {
            key == "CLAUDE_SECURESTORAGE_CONFIG_DIR" && value == "/selected-slot"
        }));
        assert!(!result.iter().any(|(_, value)| value == "/other-slot"));
    }

    #[test]
    fn codex_selects_its_desktop_profile_before_the_chromium_singleton_check() {
        let env = vec![(
            "CODEX_ELECTRON_USER_DATA_PATH".into(),
            "C:\\profiles\\relay desktop".into(),
        )];
        assert_eq!(
            desktop_arguments(Client::Codex, &env),
            vec!["--user-data-dir=C:\\profiles\\relay desktop"]
        );
        assert!(desktop_arguments(Client::ClaudeCode, &env).is_empty());
        assert!(desktop_arguments(Client::ClaudeDesktop, &env).is_empty());
    }

    /// 反重力 IDE 起的时候要补一个**随机**调试端口，汉化引擎才有 `DevToolsActivePort` 可读。
    ///
    /// 两件事一起钉住：
    ///
    /// - 端口必须是 `0`（让 Chromium 自己挑）。写死某个号码在别人机器上会撞占用，
    ///   而症状是「汉化偶尔不生效」，查不出来；
    /// - **Hub 不许跟着补** —— 它自己的 `main.js` 已经补过了。
    #[test]
    fn only_the_antigravity_ide_gets_a_debug_port_and_it_is_a_random_one() {
        assert_eq!(
            desktop_arguments(Client::AntigravityIde, &[]),
            vec!["--remote-debugging-port=0"]
        );
        assert!(desktop_arguments(Client::Antigravity, &[]).is_empty());
        assert!(desktop_arguments(Client::ClaudeCode, &[]).is_empty());
        assert!(desktop_arguments(Client::ClaudeDesktop, &[]).is_empty());
        assert!(desktop_arguments(Client::Codex, &[]).is_empty());
    }

    /// 0.30.0：IDE 槽位 = `--user-data-dir`。目录从 env 里那一个键来；别的 client 不吃它。
    #[test]
    fn an_antigravity_ide_slot_becomes_a_user_data_dir_switch_next_to_the_debug_port() {
        let env = vec![(
            ANTIGRAVITY_IDE_USER_DATA_ENV.to_string(),
            "C:\\slots\\work one\\user-data".to_string(),
        )];
        assert_eq!(
            desktop_arguments(Client::AntigravityIde, &env),
            vec![
                "--remote-debugging-port=0",
                "--user-data-dir=C:\\slots\\work one\\user-data"
            ]
        );
        assert!(
            desktop_arguments(Client::Antigravity, &env).is_empty(),
            "Hub 没有槽位"
        );
        assert!(desktop_arguments(Client::Codex, &env).is_empty());
    }

    /// 阶段 4：Gemini CLI 的中转那一档起的是 `node <入口脚本>`，脚本从 env 里那一个键来；别的 client 不吃它。
    #[test]
    fn gemini_cli_gets_its_entry_script_as_the_only_argument() {
        let env = vec![(
            GEMINI_CLI_ENTRY_ENV.to_string(),
            "C:\\npm\\node_modules\\@google\\gemini-cli\\bundle\\gemini.js".to_string(),
        )];
        assert_eq!(
            desktop_arguments(Client::GeminiCli, &env),
            vec!["C:\\npm\\node_modules\\@google\\gemini-cli\\bundle\\gemini.js"]
        );
        assert!(desktop_arguments(Client::GeminiCli, &[]).is_empty());
        assert!(desktop_arguments(Client::ClaudeCode, &env).is_empty());
        assert!(desktop_arguments(Client::GrokBuild, &env).is_empty());
    }

    /// 把 shell 当启动目标会毁掉它的开关 —— 这条钉住那道拦截。
    ///
    /// 实机复现过（0.29.0 之前的 `gemini_cli_install`）：`"cmd.exe" "/k" "npm install …"`
    /// 里那个加了引号的 `/k`，`cmd` 不认，于是 npm 一次都没跑起来，而窗口留在原地 ——
    /// 界面上却是一句「已打开安装窗口」。
    #[test]
    fn a_shell_can_never_be_the_launch_target_when_it_has_switches() {
        let args = vec!["/k".to_string(), "npm install -g whatever".to_string()];
        for shell in [
            r"C:\Windows\System32\cmd.exe",
            "cmd.exe",
            "CMD.EXE",
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
            "pwsh.exe",
        ] {
            let err = reject_shell_entrypoint(shell, &args)
                .expect_err("shell + 开关必须被拦下来")
                .to_string();
            assert!(
                err.contains("winget::run_streaming"),
                "报错要指出替代做法，实际是：{err}"
            );
        }
        // 不带参数的 shell 是合法的（起一个交互窗口），普通程序一律放行。
        assert!(reject_shell_entrypoint("cmd.exe", &[]).is_ok());
        assert!(reject_shell_entrypoint(r"C:\Program Files\nodejs\node.exe", &args).is_ok());
        // 路径里带 cmd 字样但不是 shell 的，别误伤。
        assert!(reject_shell_entrypoint(r"C:\tools\cmdline-tool.exe", &args).is_ok());
    }
}
