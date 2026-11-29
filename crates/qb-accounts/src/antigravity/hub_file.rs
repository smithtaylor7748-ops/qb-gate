//! 反重力 Hub 登录在本机存成哪几个文件、怎么加密读写（2026-11-28）。
//!
//! 从 [`super::hub_slot`] 拆出来的叶子：[`super::account`]（列账户时画 Hub 那一半、并账户时挪文件）与
//! `hub_slot`（存与换）都要用它，放在任何一边都会让两个模块互相依赖（`src-tauri/tests/architecture.rs`
//! 的模块环护栏不许）。这里只碰本面板自己的文件，**不碰凭据管理器**；凭据管理器那一侧在 `hub_slot` 的 `HubStore`。

use crate::antigravity::hub;
use crate::config_io;
use crate::error::{GateError, Result};
use qb_platform::credentials::Secret;
use std::path::{Path, PathBuf};

const SLOT_FILE: &str = "hub-login.dpapi";
const PREV_FILE: &str = "hub-login.prev.dpapi";
const UNASSIGNED_FILE: &str = "hub-unassigned.dpapi";
const UNASSIGNED_PREV_FILE: &str = "hub-unassigned.prev.dpapi";

// ------------------------------------------------------------------ 文件

/// 一条槽位存着的那份 Hub 登录。
pub(super) fn slot_file(root: &Path, id: &str) -> PathBuf {
    root.join(id).join(SLOT_FILE)
}

pub(super) fn prev_file(root: &Path, id: &str) -> PathBuf {
    root.join(id).join(PREV_FILE)
}

pub(super) fn unassigned_file(root: &Path) -> PathBuf {
    root.join(UNASSIGNED_FILE)
}

pub(super) fn unassigned_prev_file(root: &Path) -> PathBuf {
    root.join(UNASSIGNED_PREV_FILE)
}

/// 读一份加密存着的登录。没有这个文件是 `Ok(None)`；文件在、解不开是 `Err`（**不是「没有」**）。
pub(super) fn read_sealed(path: &Path) -> Result<Option<Secret>> {
    let Some(bytes) = config_io::read_optional(path)? else {
        return Ok(None);
    };
    let text = String::from_utf8(bytes)
        .map_err(|_| GateError::Other("存着的 Hub 登录文件已损坏".into()))?;
    let text = text.trim();
    // 只认本面板写出来的两种前缀。没前缀的东西 `secret::open` 会当明文原样还回来，
    // 那样一份被改坏的文件就会被原样写进凭据管理器。
    if !(text.starts_with("dpapi:") || text.starts_with("plain:")) {
        return Err(GateError::Other("存着的 Hub 登录文件已损坏".into()));
    }
    let plain = qb_platform::secret::open(text).ok_or_else(|| {
        GateError::Other("存着的 Hub 登录解不开（不是这台电脑上这个 Windows 用户存的）".into())
    })?;
    if plain.is_empty() {
        return Ok(None);
    }
    Ok(Some(Secret::new(plain.into_bytes())))
}

pub(super) fn write_sealed(path: &Path, blob: &[u8]) -> Result<()> {
    let text = std::str::from_utf8(blob)
        .map_err(|_| GateError::Other("Hub 的凭据不是文本，没法按账户存".into()))?;
    if text.is_empty() {
        return Err(GateError::Other("不存空的 Hub 登录".into()));
    }
    let sealed = qb_platform::secret::seal(text)?;
    let dir = path
        .parent()
        .ok_or_else(|| GateError::Other("Hub 登录的存放位置没有父目录".into()))?;
    config_io::ensure_plain_path(dir)?;
    std::fs::create_dir_all(dir)?;
    config_io::replace(path, Some(sealed.as_bytes()))
}

/// 同一块盘上挪一个文件（并账户时把 Hub 那一份挪过去）。目标已经有了就拒绝。
pub(super) fn move_file(from: &Path, to: &Path) -> Result<()> {
    if to.exists() {
        return Err(GateError::Other(format!("{} 已经存在，没挪", to.display())));
    }
    let dir = to
        .parent()
        .ok_or_else(|| GateError::Other("目标位置没有父目录".into()))?;
    config_io::ensure_plain_path(dir)?;
    std::fs::create_dir_all(dir)?;
    std::fs::rename(from, to)?;
    Ok(())
}

/// 从 blob 的 `id_token` 载荷解出邮箱。解不出来就是 `None`（只给界面看，不据此放行任何东西）。
pub(super) fn email_of(blob: &[u8]) -> Option<String> {
    hub::parse_blob(blob, chrono::Local::now().timestamp())
        .ok()
        .and_then(|i| i.email)
}

pub(super) fn same_account(a: &[u8], b: &[u8]) -> bool {
    match (email_of(a), email_of(b)) {
        (Some(x), Some(y)) => x.eq_ignore_ascii_case(&y),
        _ => a == b,
    }
}

/// 换下来一份之前先留底：跟要写进去的不是同一个账户才留（同一个账户只是令牌换新了）。
pub(super) fn keep_previous(prev: &Path, old: &Secret, new: &[u8]) -> Result<()> {
    if !same_account(old.as_bytes(), new) {
        write_sealed(prev, old.as_bytes())?;
    }
    Ok(())
}

// ------------------------------------------------------------------ 界面要的

/// 一条槽位的 Hub 那一半（[`account::list`] 用）。只读本面板存的文件，不碰凭据管理器 ——
/// 「凭据管理器里那份此刻是谁」由编排层叠上去（`qb-app::usecase::antigravity_ops`）。
pub(super) struct HubHalf {
    pub logged_in: bool,
    pub email: Option<String>,
    pub live: bool,
    pub unreadable: bool,
    pub state: String,
}

pub(super) fn half_of(root: &Path, id: &str, live: bool) -> HubHalf {
    match read_sealed(&slot_file(root, id)) {
        Ok(Some(blob)) => HubHalf {
            logged_in: true,
            email: email_of(blob.as_bytes()),
            live,
            unreadable: false,
            state: if live {
                "Hub 现在用的就是这一条的登录".into()
            } else {
                "存着一份 Hub 登录：从面板用这一条起 Hub 时换上".into()
            },
        },
        Ok(None) => HubHalf {
            logged_in: false,
            email: None,
            live,
            unreadable: false,
            state: if live {
                "Hub 现在归这一条，还没登录：在 Hub 窗口里登，登完记到这一条".into()
            } else {
                "还没有 Hub 登录：从面板用这一条起 Hub，在它窗口里登".into()
            },
        },
        Err(e) => HubHalf {
            logged_in: false,
            email: None,
            live,
            unreadable: true,
            state: e.to_string(),
        },
    }
}
