//! 只读基准：对 `~/.claude/projects`（或 `--dir` 指定的目录）连扫两次，
//! 打印冷启动与缓存热命中各自的耗时、文件数、读取字节数与估算缓存内存。
//!
//! ⛔ 纯只读：不打开任何数据库，不写任何文件，不连网络，不写死用户名路径。
//!
//! 用法：
//!   cargo run --release -p qb-accounts --example token-scan-bench
//!   cargo run --release -p qb-accounts --example token-scan-bench -- --dir <claude-dir>

use qb_accounts::accounts::tokens::{OwnerIndex, OwnerIndexCache, SlotRef, TranscriptCache};
use qb_accounts::accounts::AccountRoots;
use std::path::PathBuf;
use std::time::Instant;

fn fmt_mb(bytes: u64) -> String {
    format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut claude_dir: Option<PathBuf> = None;
    let mut include_owner_index = true;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dir" => {
                claude_dir = args.next().map(PathBuf::from);
            }
            "--no-owner-index" => include_owner_index = false,
            other => {
                eprintln!("未知参数：{other}");
                std::process::exit(2);
            }
        }
    }

    let claude_dir =
        claude_dir.unwrap_or_else(|| dirs::home_dir().expect("读不到用户主目录").join(".claude"));
    let projects = claude_dir.join("projects");
    if !projects.is_dir() {
        eprintln!("目录不存在：{}", projects.display());
        std::process::exit(1);
    }

    println!("目标目录：{}", projects.display());

    let mut owner_index = OwnerIndex::empty();
    if include_owner_index {
        let profiles = AccountRoots::current().desktop_profile_dirs();
        if !profiles.is_empty() {
            let mut idx_cache = OwnerIndexCache::new();
            let o1 = Instant::now();
            let (idx1, os1) = idx_cache.scan(&profiles);
            let od1 = o1.elapsed();
            let o2 = Instant::now();
            let (idx2, os2) = idx_cache.scan(&profiles);
            let od2 = o2.elapsed();
            println!(
                "\n[OwnerIndex] 目录 {} 个 | 映射 {} 条 | 估算内存 {}",
                profiles.len(),
                idx1.len(),
                fmt_mb(idx_cache.approximate_memory_bytes() as u64),
            );
            println!(
                "  第 1 次：{:.1} ms | 读取 {} | 全读 {} · 命中 {}",
                od1.as_secs_f64() * 1000.0,
                fmt_mb(os1.bytes_read),
                os1.files_full_read,
                os1.files_cache_hit,
            );
            println!(
                "  第 2 次：{:.1} ms | 读取 {} | 全读 {} · 命中 {} | 条数一致：{}",
                od2.as_secs_f64() * 1000.0,
                fmt_mb(os2.bytes_read),
                os2.files_full_read,
                os2.files_cache_hit,
                idx1.len() == idx2.len(),
            );
            owner_index = idx1;
        }
    }

    // 走 `default_dir` 路径：同时压测主转写解析与第 ③ 级 `ownerAccountUuid` 归属判定及缓存。
    let mut cache = TranscriptCache::new();
    let slots = vec![SlotRef {
        label: "bench".into(),
        dir: claude_dir.join("__bench_empty_slot__"),
        account_uuid: None,
    }];

    let t1 = Instant::now();
    let (res1, s1) = cache.scan_all_slots(&slots, Some(&claude_dir), &owner_index);
    let d1 = t1.elapsed();
    let u1 = &res1.slots[0].1;
    let mem_bytes = cache.approximate_memory_bytes() as u64;

    println!(
        "\n[第 1 次 · 冷扫] 耗时 {:.1} ms | 读取 {} ({} 字节) | 全读 {} · 续读 {} · 命中 {}",
        d1.as_secs_f64() * 1000.0,
        fmt_mb(s1.bytes_read),
        s1.bytes_read,
        s1.files_full_read,
        s1.files_tail_read,
        s1.files_cache_hit,
    );
    println!(
        "  文件 {} (失败 {}) | 已归属桶 {} | 未归属桶 {} | 缓存唯一条目 {} | 缓存估算内存 {}",
        u1.files_read,
        u1.files_failed,
        res1.other_accounts.len(),
        u1.unattributed.len(),
        cache.cached_entry_count(),
        fmt_mb(mem_bytes),
    );

    let t2 = Instant::now();
    let (res2, s2) = cache.scan_all_slots(&slots, Some(&claude_dir), &owner_index);
    let d2 = t2.elapsed();
    let u2 = &res2.slots[0].1;
    let ratio = if s1.bytes_read > 0 {
        s2.bytes_read as f64 / s1.bytes_read as f64 * 100.0
    } else {
        0.0
    };

    println!(
        "\n[第 2 次 · 热扫] 耗时 {:.1} ms | 读取 {} ({} 字节, 占第 1 次 {:.4}%) | 全读 {} · 续读 {} · 命中 {}",
        d2.as_secs_f64() * 1000.0,
        fmt_mb(s2.bytes_read),
        s2.bytes_read,
        ratio,
        s2.files_full_read,
        s2.files_tail_read,
        s2.files_cache_hit,
    );
    let same = u1.unattributed == u2.unattributed
        && res1.other_accounts == res2.other_accounts
        && u1.files_read == u2.files_read;
    println!("  两次扫描结果一致：{same}");
}
