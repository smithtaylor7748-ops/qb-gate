//! 反重力 Hub 的登录按账户槽位存、起 Hub 时换（2026-11-28，使用者要的）。
//!
//! # 为什么要有这一半
//!
//! 使用者原话：「我明明新建了账户槽位，但启动反重力后显示的还是以前的账户，退出账户重新登陆后，
//! 以前的账户也随着一起切换，没有保留账户凭据。」原因：Hub 把登录存在 Windows 凭据管理器的
//! **一条**通用凭据里（`gemini:antigravity`，见 [`super::hub`]），这个 Windows 用户就这一条；
//! 0.32.0 起账户槽位只换 IDE 的 `--user-data-dir` 和 Gemini CLI 的 `GEMINI_CLI_HOME`，
//! Hub 一直用凭据管理器里那唯一一份 —— 新槽位里看到旧账户，在里面退出重登就把那唯一一份换掉了。
//!
//! 凭据管理器按用户全局，目录隔不开，能做的只有「换」：每条槽位自己存一份 Hub 登录，
//! 起 Hub 之前换进凭据管理器。Cockpit Tools 的「切号」也是这一类做法（写系统凭据、
//! 同步回退文件、重启 Hub）；这里只参考了那几条**行为事实**，代码是自己写的
//! （它是 CC BY-NC-SA 4.0，`CLAUDE.md` 硬约束 9）。
//!
//! # 存在哪
//!
//! | 东西 | 位置 | 怎么存 |
//! |---|---|---|
//! | 一条槽位的 Hub 登录 | `<槽位根>\<id>\hub-login.dpapi` | 凭据 blob 原样，`secret::seal`（DPAPI：只有同一个 Windows 用户在同一台机器上解得开） |
//! | 被换下来的上一份（换成了别的账户时） | `<槽位根>\<id>\hub-login.prev.dpapi` | 同上，只留一份，防手滑丢登录 |
//! | 还没归到任何槽位的那份 | `<槽位根>\hub-unassigned.dpapi`（上一份 `hub-unassigned.prev.dpapi`） | 同上 |
//! | 凭据管理器里现在那份记在谁名下 | `index.json` 的 `hub_owner` | 槽位 id |
//!
//! blob **原样**存、原样写回：不解析、不改令牌，只从 `id_token` 的载荷解一个邮箱给界面看
//! （[`super::hub::parse_blob`]）。不进日志、不进审计、不进任何返回给界面的结构。
//!
//! # 起 Hub 的那一刻（[`prepare_launch`]，Hub 已经关干净之后）
//!
//! 1. **先存**（[`settle`]）：凭据管理器里现在那份存回 `hub_owner` 那一条 —— Hub 自己换新的令牌、
//!    使用者在 Hub 里退出重登的新账户，都在这一步记下来；Hub 里退出了（凭据没了）就把那一条存着的
//!    挪成 `prev`。
//! 2. **再换**：激活槽位存着一份就写进凭据管理器；**还没有就删掉凭据管理器里那条**，Hub 打开就是
//!    登录页，在它窗口里登完，下一次存的时候就记到这一条。
//! 3. `hub_owner` = 激活槽位。
//!
//! ⛔ 删之前必须核实现在那份已经存在某个文件里（[`persisted`]）—— 一份没存下来的登录被删掉是不可撤销的。
//! ⛔ Hub 开着的时候不换：它的语言服务器内存里拿着令牌，换新时会把旧的写回去，盖掉刚换进去的。
//! 所以「换」只在起 Hub 那条路上、关干净之后做；切换激活槽位只「存」不「换」。
//!
//! # 回退文件
//!
//! Hub 的语言服务器在凭据管理器不可用时会退回去读 `~\.gemini\jetski-standalone-oauth-token`。
//! 那个文件**只在已经存在时**跟着换（换进去同一份；清空时删掉），不新建 —— 不跟着换的话，
//! 凭据管理器偶尔超时，Hub 就从回退文件里把上一个账户「复活」了。
//!
//! # 升级：之前就有的那份登录归谁
//!
//! 升级之前凭据管理器里那份没有主人（`hub_owner` 是 `None`）。⛔ **不猜着塞给激活槽位** ——
//! 使用者遇到的正是「新槽位里显示旧账户」。按顺序：
//!
//! 1. 跟某条槽位存着的那份一字不差 → 就是那一条；
//! 2. 邮箱跟**恰好一条**槽位对得上（IDE 那一半写下的邮箱，或它存着的 Hub 登录的邮箱）→ 归那一条；
//! 3. 只有一条槽位、它还没存 Hub 登录 → 归它（单账户的人升级后什么都不用做）；
//! 4. 都不是 → 另存为「未归属」，界面上给一颗「归到当前账户」（[`adopt_unassigned`]）。
//!
//! # 合规
//!
//! 换号只在使用者从面板起 Hub 时发生（选了哪条槽位就是哪条），没有定时器、不看额度；
//! 任意时刻 Hub 只用一个账户。跟 Claude / Codex 的槽位同一条边界（`DISCLAIMER.md` §4）。

use crate::antigravity::hub_file::{
    email_of, keep_previous, prev_file, read_sealed, slot_file, unassigned_file,
    unassigned_prev_file, write_sealed,
};
use crate::antigravity::{account, hub, status};
use crate::config_io;
use crate::error::{GateError, Result};
use qb_platform::credentials::Secret;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Hub 凭据上那个「用户」栏。反重力自己写的就是它（`cmdkey /list`：`User: antigravity`）。
pub const HUB_CREDENTIAL_USER: &str = "antigravity";
/// Hub 语言服务器的回退文件名（凭据管理器不可用时它读这个），在 `~\.gemini` 下。
pub const FALLBACK_FILE: &str = "jetski-standalone-oauth-token";

/// 一个进程里同时只有一处在存 / 换（界面刷新、切换、起 Hub 可能同时到）。
static LOCK: Mutex<()> = Mutex::new(());

fn lock() -> std::sync::MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

/// Hub 的登录此刻存在哪。真的那一份是 [`SystemStore`]；单测换成内存里的假存储 ——
/// ⛔ 单测不许对真的凭据管理器写东西。
pub trait HubStore {
    fn read(&self) -> Result<Option<Secret>>;
    fn write(&self, blob: &[u8]) -> Result<()>;
    fn delete(&self) -> Result<()>;
}

/// 真的那一份：凭据管理器里的 `gemini:antigravity`，外加**已经存在的**回退文件。
pub struct SystemStore {
    fallback: PathBuf,
}

impl SystemStore {
    pub fn new() -> Self {
        let home = dirs::home_dir().unwrap_or_default();
        Self {
            fallback: home.join(".gemini").join(FALLBACK_FILE),
        }
    }
}

impl Default for SystemStore {
    fn default() -> Self {
        Self::new()
    }
}

impl HubStore for SystemStore {
    fn read(&self) -> Result<Option<Secret>> {
        qb_platform::credentials::read_generic(hub::HUB_CREDENTIAL_TARGET)
    }

    fn write(&self, blob: &[u8]) -> Result<()> {
        qb_platform::credentials::write_generic(
            hub::HUB_CREDENTIAL_TARGET,
            HUB_CREDENTIAL_USER,
            blob,
        )?;
        if self.fallback.is_file() {
            config_io::ensure_plain_path(&self.fallback)?;
            config_io::replace(&self.fallback, Some(blob))?;
        }
        Ok(())
    }

    fn delete(&self) -> Result<()> {
        qb_platform::credentials::delete_generic(hub::HUB_CREDENTIAL_TARGET)?;
        if self.fallback.is_file() {
            config_io::ensure_plain_path(&self.fallback)?;
            config_io::replace(&self.fallback, None)?;
        }
        Ok(())
    }
}

/// 还没归到任何槽位的那份 Hub 登录的邮箱。`Ok(None)` = 没有这一份；
/// `Ok(Some(None))` = 有，但邮箱解不出来。
pub fn unassigned_email(root: &Path) -> Result<Option<Option<String>>> {
    Ok(read_sealed(&unassigned_file(root))?.map(|b| email_of(b.as_bytes())))
}

/// 凭据管理器里那份此刻记在哪条名下（槽位已经不在了就是 `None`）。
pub fn owner(root: &Path) -> Result<Option<String>> {
    let index = account::load(root)?;
    Ok(index
        .hub_owner
        .filter(|o| index.slots.iter().any(|e| &e.id == o)))
}

// ------------------------------------------------------------------ 存

/// 这一次「存」做了什么（写审计用，不含任何令牌与邮箱）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Settled {
    /// 没有账户槽位：Hub 照旧单一身份，什么都没动。
    NoSlots,
    Unchanged,
    /// 凭据管理器里那份存回了它的主人（令牌换新 / 在 Hub 里换了账户）。
    Saved {
        slot: String,
    },
    /// Hub 里退出了登录：主人存着的那份挪成了上一份。
    LoggedOut {
        slot: String,
    },
    /// 升级前就有的那份认出了主人。
    Adopted {
        slot: String,
    },
    /// 升级前就有的那份认不出主人，另存为「未归属」。
    Unassigned,
}

/// 把凭据管理器里现在那份记到它的主人名下。**不改凭据管理器**，Hub 开着也能调。
pub fn settle(root: &Path, store: &dyn HubStore) -> Result<Settled> {
    let _g = lock();
    settle_locked(root, store)
}

fn settle_locked(root: &Path, store: &dyn HubStore) -> Result<Settled> {
    let mut index = account::load(root)?;
    if index.slots.is_empty() {
        return Ok(Settled::NoSlots);
    }
    let live = store.read()?.filter(|s| !s.is_empty());
    let owner = index
        .hub_owner
        .clone()
        .filter(|o| index.slots.iter().any(|e| &e.id == o));
    if index.hub_owner.is_some() && owner.is_none() {
        // 主人被移除 / 并走了：那份按「没有主人」再认一次。
        index.hub_owner = None;
        account::save(root, &index)?;
    }
    match owner {
        Some(owner) => settle_into_owner(root, &owner, live),
        None => match live {
            Some(live) => adopt_live(root, &mut index, &live),
            None => Ok(Settled::Unchanged),
        },
    }
}

fn settle_into_owner(root: &Path, owner: &str, live: Option<Secret>) -> Result<Settled> {
    let path = slot_file(root, owner);
    let saved = read_sealed(&path);
    match (live, saved) {
        (Some(l), Ok(Some(s))) if l.as_bytes() == s.as_bytes() => Ok(Settled::Unchanged),
        (Some(l), Ok(Some(s))) => {
            keep_previous(&prev_file(root, owner), &s, l.as_bytes())?;
            write_sealed(&path, l.as_bytes())?;
            Ok(Settled::Saved { slot: owner.into() })
        }
        (Some(l), Ok(None)) => {
            write_sealed(&path, l.as_bytes())?;
            Ok(Settled::Saved { slot: owner.into() })
        }
        (Some(l), Err(_)) => {
            // 存着的那份解不开：挪成上一份（不删），再存现在这份。
            let prev = prev_file(root, owner);
            config_io::replace(&prev, None)?;
            std::fs::rename(&path, &prev)?;
            write_sealed(&path, l.as_bytes())?;
            Ok(Settled::Saved { slot: owner.into() })
        }
        (None, Ok(Some(s))) => {
            write_sealed(&prev_file(root, owner), s.as_bytes())?;
            config_io::replace(&path, None)?;
            Ok(Settled::LoggedOut { slot: owner.into() })
        }
        (None, _) => Ok(Settled::Unchanged),
    }
}

/// 升级前就有的那份（没有主人）：按模块头「升级」那四步认主人。
fn adopt_live(root: &Path, index: &mut account::Index, live: &Secret) -> Result<Settled> {
    // 1. 跟某条存着的一字不差。
    for e in &index.slots {
        if let Ok(Some(saved)) = read_sealed(&slot_file(root, &e.id)) {
            if saved.as_bytes() == live.as_bytes() {
                index.hub_owner = Some(e.id.clone());
                account::save(root, index)?;
                return Ok(Settled::Adopted { slot: e.id.clone() });
            }
        }
    }
    // 2. 邮箱恰好对上一条；3. 只有一条、它还空着。
    let by_email =
        email_of(live.as_bytes()).and_then(|email| unique_email_slot(root, index, &email));
    let target = by_email.or_else(|| match index.slots.as_slice() {
        [only] if !slot_file(root, &only.id).exists() => Some(only.id.clone()),
        _ => None,
    });
    if let Some(id) = target {
        let path = slot_file(root, &id);
        if let Ok(Some(old)) = read_sealed(&path) {
            keep_previous(&prev_file(root, &id), &old, live.as_bytes())?;
        }
        write_sealed(&path, live.as_bytes())?;
        index.hub_owner = Some(id.clone());
        account::save(root, index)?;
        return Ok(Settled::Adopted { slot: id });
    }
    // 4. 认不出来：另存为「未归属」。原来那一份不是同一个账户就留成上一份。
    let up = unassigned_file(root);
    match read_sealed(&up) {
        Ok(Some(old)) if old.as_bytes() == live.as_bytes() => return Ok(Settled::Unassigned),
        Ok(Some(old)) => keep_previous(&unassigned_prev_file(root), &old, live.as_bytes())?,
        Ok(None) => {}
        Err(_) => {
            let prev = unassigned_prev_file(root);
            config_io::replace(&prev, None)?;
            std::fs::rename(&up, &prev)?;
        }
    }
    write_sealed(&up, live.as_bytes())?;
    Ok(Settled::Unassigned)
}

/// 邮箱对得上**恰好一条**槽位时回它。对上两条以上 = 认不出来（不猜）。
fn unique_email_slot(root: &Path, index: &account::Index, email: &str) -> Option<String> {
    let mut hits = index.slots.iter().filter(|e| {
        let ide = e
            .ide_dir
            .as_deref()
            .and_then(|dir| status::identity(dir).ok().flatten())
            .and_then(|id| id.email);
        let saved = read_sealed(&slot_file(root, &e.id))
            .ok()
            .flatten()
            .and_then(|b| email_of(b.as_bytes()));
        [ide, saved]
            .into_iter()
            .flatten()
            .any(|known| known.eq_ignore_ascii_case(email))
    });
    let first = hits.next()?;
    if hits.next().is_some() {
        return None;
    }
    Some(first.id.clone())
}

/// 这份登录是不是已经一字不差地存在某个文件里（换掉 / 删掉凭据管理器那条之前必须是）。
fn persisted(root: &Path, index: &account::Index, blob: &[u8]) -> bool {
    let same = |p: &Path| matches!(read_sealed(p), Ok(Some(s)) if s.as_bytes() == blob);
    index.slots.iter().any(|e| same(&slot_file(root, &e.id))) || same(&unassigned_file(root))
}

// ------------------------------------------------------------------ 换

/// 起 Hub 之前换上了什么（写审计、给界面一句话用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prepared {
    /// 没有账户槽位：Hub 用本机原来那份登录，什么都没动。
    NoSlots,
    /// 换上了这条槽位存着的那份（或者凭据管理器里本来就是它）。
    Restored { slot: String, label: String },
    /// 这条槽位还没有 Hub 登录：凭据管理器那条删了，Hub 会打开登录页。
    Cleared { slot: String, label: String },
}

/// 起 Hub 的那一刻调：先存（[`settle`]），再换上激活槽位那份。**调之前 Hub 必须已经关干净。**
pub fn prepare_launch(root: &Path, store: &dyn HubStore) -> Result<(Settled, Prepared)> {
    let _g = lock();
    let settled = settle_locked(root, store)?;
    let prepared = apply_locked(root, store)?;
    Ok((settled, prepared))
}

fn apply_locked(root: &Path, store: &dyn HubStore) -> Result<Prepared> {
    let mut index = account::load(root)?;
    let Some(active) = index
        .active
        .clone()
        .and_then(|a| index.slots.iter().find(|e| e.id == a).cloned())
    else {
        return Ok(Prepared::NoSlots);
    };
    // 存着的那份解不开就报错不起：起出来是别人的账户比起不来更糟。
    let saved = read_sealed(&slot_file(root, &active.id)).map_err(|e| {
        GateError::Other(format!(
            "账户「{}」存着的 Hub 登录用不了：{e}",
            active.label
        ))
    })?;
    let live = store.read()?.filter(|s| !s.is_empty());
    let unsaved =
        || GateError::Other("Hub 里现在那份登录还没存下来，没敢换掉 —— 请再点一次启动".into());
    let prepared = match saved {
        Some(s) => {
            if live.as_ref().map(|l| l.as_bytes()) != Some(s.as_bytes()) {
                if let Some(l) = &live {
                    if !persisted(root, &index, l.as_bytes()) {
                        return Err(unsaved());
                    }
                }
                store.write(s.as_bytes())?;
            }
            Prepared::Restored {
                slot: active.id.clone(),
                label: active.label.clone(),
            }
        }
        None => {
            if let Some(l) = &live {
                if !persisted(root, &index, l.as_bytes()) {
                    return Err(unsaved());
                }
                store.delete()?;
            }
            Prepared::Cleared {
                slot: active.id.clone(),
                label: active.label.clone(),
            }
        }
    };
    if index.hub_owner.as_deref() != Some(active.id.as_str()) {
        index.hub_owner = Some(active.id.clone());
        account::save(root, &index)?;
    }
    Ok(prepared)
}

// ------------------------------------------------------------------ 未归属那一份

/// 把「未归属」那份 Hub 登录归到一条槽位。那一条已经存着 Hub 登录就拒绝（不覆盖登录）。
pub fn adopt_unassigned(root: &Path, id: &str, store: &dyn HubStore) -> Result<()> {
    let _g = lock();
    if !account::valid_id(id) {
        return Err(GateError::Other("无效的反重力账户槽位".into()));
    }
    // 先把凭据管理器里那份存回主人：主人要是正是这一条、刚在 Hub 里登过，下面就会看到它已经有了。
    settle_locked(root, store)?;
    let mut index = account::load(root)?;
    if !index.slots.iter().any(|e| e.id == id) {
        return Err(GateError::Other("反重力账户槽位不存在".into()));
    }
    let up = unassigned_file(root);
    let Some(blob) = read_sealed(&up)? else {
        return Err(GateError::Other("没有还没归属的 Hub 登录".into()));
    };
    let path = slot_file(root, id);
    if path.exists() {
        return Err(GateError::Other(
            "这一条已经存着 Hub 登录了：归到一条还没有 Hub 登录的账户（可以先新建一条）".into(),
        ));
    }
    write_sealed(&path, blob.as_bytes())?;
    config_io::replace(&up, None)?;
    // 凭据管理器里现在就是这一份、又没有主人：主人就是它了。
    if index.hub_owner.is_none() {
        if let Some(live) = store.read()?.filter(|s| !s.is_empty()) {
            if live.as_bytes() == blob.as_bytes() {
                index.hub_owner = Some(id.into());
                account::save(root, &index)?;
            }
        }
    }
    Ok(())
}

/// 不要「未归属」那份了：挪成上一份（还能找回），界面不再提示。
pub fn discard_unassigned(root: &Path) -> Result<()> {
    let _g = lock();
    let up = unassigned_file(root);
    if !up.exists() {
        return Ok(());
    }
    let prev = unassigned_prev_file(root);
    config_io::replace(&prev, None)?;
    std::fs::rename(&up, &prev)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::antigravity::hub_file::half_of;
    use base64::Engine as _;
    use std::cell::RefCell;

    /// 内存里的假凭据管理器。⛔ 单测不碰真的那一条。
    #[derive(Default)]
    struct FakeStore {
        blob: RefCell<Option<Vec<u8>>>,
        writes: RefCell<u32>,
        deletes: RefCell<u32>,
    }

    impl FakeStore {
        fn with(blob: &[u8]) -> Self {
            let s = Self::default();
            *s.blob.borrow_mut() = Some(blob.to_vec());
            s
        }
        fn current(&self) -> Option<Vec<u8>> {
            self.blob.borrow().clone()
        }
        fn set(&self, blob: Option<&[u8]>) {
            *self.blob.borrow_mut() = blob.map(<[u8]>::to_vec);
        }
    }

    impl HubStore for FakeStore {
        fn read(&self) -> Result<Option<Secret>> {
            Ok(self.blob.borrow().clone().map(Secret::new))
        }
        fn write(&self, blob: &[u8]) -> Result<()> {
            *self.writes.borrow_mut() += 1;
            *self.blob.borrow_mut() = Some(blob.to_vec());
            Ok(())
        }
        fn delete(&self) -> Result<()> {
            *self.deletes.borrow_mut() += 1;
            *self.blob.borrow_mut() = None;
            Ok(())
        }
    }

    /// 造一份形状同 Hub 那条凭据的 blob（假令牌、假邮箱）。
    fn blob(email: &str, token: &str) -> Vec<u8> {
        let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let payload = engine.encode(format!(
            r#"{{"email":"{email}","email_verified":true,"exp":4102444800}}"#
        ));
        format!(
            r#"{{"auth_method":"consumer","id_token":"e30.{payload}.sig","token":{{"access_token":"{token}","refresh_token":"r-{token}","token_type":"Bearer","expiry":"2030-01-01T00:00:00Z"}}}}"#
        )
        .into_bytes()
    }

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("qb-hub-slot-{name}-{}", config_io::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn new_slot(root: &Path, label: &str) -> String {
        account::create(root, label, None).unwrap()
    }

    fn saved(root: &Path, id: &str) -> Option<Vec<u8>> {
        read_sealed(&slot_file(root, id))
            .unwrap()
            .map(|s| s.as_bytes().to_vec())
    }

    #[test]
    fn a_new_slot_starts_the_hub_logged_out_and_keeps_the_old_login() {
        // 使用者报的那一幕：已经有一条「测试」（IDE 登的是别的账户），Hub 登着 A；新建「bug」并切过去。
        let root = temp_root("new-slot");
        let old = new_slot(&root, "测试");
        let new = new_slot(&root, "bug");
        account::select(&root, &new).unwrap();
        let a = blob("a@example.com", "t1");
        let store = FakeStore::with(&a);

        let (settled, prepared) = prepare_launch(&root, &store).unwrap();
        // 认不出 A 是谁的（两条槽位都没存过、邮箱也对不上）：另存为未归属，不塞给新槽位。
        assert_eq!(settled, Settled::Unassigned);
        assert!(matches!(prepared, Prepared::Cleared { ref slot, .. } if *slot == new));
        assert_eq!(store.current(), None, "新槽位起 Hub 应该是登录页");
        assert_eq!(
            unassigned_email(&root).unwrap(),
            Some(Some("a@example.com".into()))
        );
        assert_eq!(saved(&root, &old), None);
        assert_eq!(saved(&root, &new), None);

        // 在 Hub 里登了 B；下次起之前存回「bug」。A 还在未归属里。
        let b = blob("b@example.com", "t2");
        store.set(Some(&b));
        assert_eq!(
            settle(&root, &store).unwrap(),
            Settled::Saved { slot: new.clone() }
        );
        assert_eq!(saved(&root, &new), Some(b.clone()));

        // A 归到「测试」，切回「测试」起 Hub：换上 A；「bug」那份 B 原样留着。
        adopt_unassigned(&root, &old, &store).unwrap();
        account::select(&root, &old).unwrap();
        let (_, prepared) = prepare_launch(&root, &store).unwrap();
        assert!(matches!(prepared, Prepared::Restored { ref slot, .. } if *slot == old));
        assert_eq!(store.current(), Some(a.clone()));
        assert_eq!(saved(&root, &new), Some(b.clone()));
        assert_eq!(unassigned_email(&root).unwrap(), None);

        // 再切回「bug」：换上 B。
        account::select(&root, &new).unwrap();
        prepare_launch(&root, &store).unwrap();
        assert_eq!(store.current(), Some(b));
        assert_eq!(saved(&root, &old), Some(a));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_single_slot_adopts_the_existing_login_so_one_account_users_notice_nothing() {
        let root = temp_root("single");
        let only = new_slot(&root, "我");
        let a = blob("a@example.com", "t1");
        let store = FakeStore::with(&a);
        let (settled, prepared) = prepare_launch(&root, &store).unwrap();
        assert_eq!(settled, Settled::Adopted { slot: only.clone() });
        assert!(matches!(prepared, Prepared::Restored { .. }));
        assert_eq!(store.current(), Some(a.clone()));
        assert_eq!(*store.writes.borrow(), 0, "本来就是它，不用重写");
        assert_eq!(*store.deletes.borrow(), 0);
        assert_eq!(saved(&root, &only), Some(a));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn no_slots_means_the_hub_keeps_its_own_login_untouched() {
        let root = temp_root("none");
        let a = blob("a@example.com", "t1");
        let store = FakeStore::with(&a);
        let (settled, prepared) = prepare_launch(&root, &store).unwrap();
        assert_eq!(settled, Settled::NoSlots);
        assert_eq!(prepared, Prepared::NoSlots);
        assert_eq!(store.current(), Some(a));
        assert_eq!(*store.writes.borrow() + *store.deletes.borrow(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_refreshed_token_is_saved_back_without_keeping_a_previous_copy() {
        let root = temp_root("refresh");
        let only = new_slot(&root, "我");
        let store = FakeStore::with(&blob("a@example.com", "t1"));
        prepare_launch(&root, &store).unwrap();
        // Hub 自己换新了令牌：同一个账户，存回去、不留上一份。
        let refreshed = blob("a@example.com", "t9");
        store.set(Some(&refreshed));
        assert_eq!(
            settle(&root, &store).unwrap(),
            Settled::Saved { slot: only.clone() }
        );
        assert_eq!(saved(&root, &only), Some(refreshed));
        assert!(!prev_file(&root, &only).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn relogin_with_another_account_inside_the_hub_keeps_the_old_one_as_previous() {
        let root = temp_root("relogin");
        let only = new_slot(&root, "我");
        let a = blob("a@example.com", "t1");
        let store = FakeStore::with(&a);
        prepare_launch(&root, &store).unwrap();
        let b = blob("b@example.com", "t2");
        store.set(Some(&b));
        settle(&root, &store).unwrap();
        assert_eq!(saved(&root, &only), Some(b));
        assert_eq!(
            read_sealed(&prev_file(&root, &only))
                .unwrap()
                .map(|s| s.as_bytes().to_vec()),
            Some(a)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn logging_out_inside_the_hub_clears_the_slot_but_keeps_a_previous_copy() {
        let root = temp_root("logout");
        let only = new_slot(&root, "我");
        let a = blob("a@example.com", "t1");
        let store = FakeStore::with(&a);
        prepare_launch(&root, &store).unwrap();
        store.set(None);
        assert_eq!(
            settle(&root, &store).unwrap(),
            Settled::LoggedOut { slot: only.clone() }
        );
        assert_eq!(saved(&root, &only), None);
        assert!(prev_file(&root, &only).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_email_that_matches_exactly_one_slot_finds_its_owner_on_upgrade() {
        let root = temp_root("email");
        let x = new_slot(&root, "x");
        let y = new_slot(&root, "y");
        let a = blob("a@example.com", "t1");
        // y 以前存过 A 的另一份（令牌旧）：邮箱对得上 y。
        write_sealed(&slot_file(&root, &y), &blob("A@example.com", "old")).unwrap();
        let store = FakeStore::with(&a);
        assert_eq!(
            settle(&root, &store).unwrap(),
            Settled::Adopted { slot: y.clone() }
        );
        assert_eq!(saved(&root, &y), Some(a));
        assert_eq!(saved(&root, &x), None);
        assert_eq!(owner(&root).unwrap(), Some(y));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn switching_slots_only_saves_and_never_touches_the_credential() {
        // 切换激活槽位时 Hub 可能开着：只「存」不「换」。
        let root = temp_root("switch");
        let x = new_slot(&root, "x");
        let y = new_slot(&root, "y");
        account::select(&root, &x).unwrap();
        let store = FakeStore::with(&blob("a@example.com", "t1"));
        prepare_launch(&root, &store).unwrap(); // 未归属 + 清空，主人 = x
        let b = blob("b@example.com", "t2");
        store.set(Some(&b));
        account::select(&root, &y).unwrap();
        let before = (*store.writes.borrow(), *store.deletes.borrow());
        settle(&root, &store).unwrap();
        assert_eq!(saved(&root, &x), Some(b.clone()));
        assert_eq!((*store.writes.borrow(), *store.deletes.borrow()), before);
        assert_eq!(store.current(), Some(b));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_slot_that_already_has_a_login_refuses_the_unassigned_one() {
        let root = temp_root("adopt-refuse");
        let x = new_slot(&root, "x");
        let _y = new_slot(&root, "y");
        write_sealed(&slot_file(&root, &x), &blob("x@example.com", "tx")).unwrap();
        write_sealed(&unassigned_file(&root), &blob("a@example.com", "ta")).unwrap();
        let store = FakeStore::default();
        assert!(adopt_unassigned(&root, &x, &store).is_err());
        assert!(unassigned_file(&root).exists(), "拒绝时不许动未归属那一份");
        discard_unassigned(&root).unwrap();
        assert_eq!(unassigned_email(&root).unwrap(), None);
        assert!(unassigned_prev_file(&root).exists(), "不要了也留一份上一份");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_damaged_saved_file_stops_the_launch_instead_of_starting_someone_else() {
        let root = temp_root("damaged");
        let x = new_slot(&root, "x");
        let _y = new_slot(&root, "y");
        std::fs::write(slot_file(&root, &x), b"dpapi:zz").unwrap();
        let a = blob("a@example.com", "t1");
        let store = FakeStore::with(&a);
        // 激活槽位（x）存着的那份解不开：报错不起，凭据管理器原样不动；现在那份先存成了未归属。
        assert!(prepare_launch(&root, &store).is_err());
        assert_eq!(store.current(), Some(a));
        assert_eq!(*store.writes.borrow() + *store.deletes.borrow(), 0);
        assert_eq!(
            unassigned_email(&root).unwrap(),
            Some(Some("a@example.com".into()))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_owner_with_a_damaged_file_keeps_it_as_previous_and_saves_the_live_login() {
        let root = temp_root("damaged-owner");
        let x = new_slot(&root, "x");
        let mut index = account::load(&root).unwrap();
        index.hub_owner = Some(x.clone());
        account::save(&root, &index).unwrap();
        std::fs::write(slot_file(&root, &x), b"garbage").unwrap();
        let a = blob("a@example.com", "t1");
        let store = FakeStore::with(&a);
        assert_eq!(
            settle(&root, &store).unwrap(),
            Settled::Saved { slot: x.clone() }
        );
        assert_eq!(saved(&root, &x), Some(a));
        assert_eq!(std::fs::read(prev_file(&root, &x)).unwrap(), b"garbage");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn attaching_moves_the_hub_login_and_its_ownership() {
        let root = temp_root("attach");
        let x = new_slot(&root, "x");
        let y = new_slot(&root, "y");
        account::select(&root, &x).unwrap();
        let a = blob("a@example.com", "t1");
        write_sealed(&slot_file(&root, &y), &a).unwrap();
        // y 的 IDE / CLI 两半拿掉，才能并进 x（另两半的规矩照旧）。
        let mut index = account::load(&root).unwrap();
        for e in index.slots.iter_mut() {
            if e.id == x {
                e.ide_dir = None;
                e.cli_dir = None;
            }
        }
        index.hub_owner = Some(y.clone());
        account::save(&root, &index).unwrap();
        account::select(&root, &x).unwrap();
        account::attach(&root, &x, &y).unwrap();
        assert_eq!(saved(&root, &x), Some(a));
        assert_eq!(owner(&root).unwrap(), Some(x));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_half_never_reports_a_damaged_file_as_logged_out() {
        let root = temp_root("half");
        let x = new_slot(&root, "x");
        std::fs::write(slot_file(&root, &x), b"garbage").unwrap();
        let h = half_of(&root, &x, false);
        assert!(!h.logged_in);
        assert!(h.unreadable, "解不开 ≠ 没登录（§7.17）");
        let _ = std::fs::remove_dir_all(&root);
    }
}
