//! Pure executable-path check shared by storage guards. Never inspects user data.
//!
//! 认两种 cargo 测试程序布局（和 `qb-platform::repository` 里的护栏同一套规则）：
//! * 旧布局（Rust 1.99 及以前）：`<target>/<profile>/deps/<crate>-<16 位十六进制>`；
//! * 新布局（Rust 1.100 起）：`<target>/<profile>/build/<crate>/<16 位十六进制>/out/<crate>-<16 位十六进制>`。
use std::path::Path;

pub fn running_in_a_test_binary(exe: Option<&Path>) -> bool {
    fn hex16(s: &str) -> bool {
        s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit())
    }
    fn name(p: Option<&Path>) -> Option<&str> {
        p.and_then(Path::file_name).and_then(|n| n.to_str())
    }
    let Some(exe) = exe else { return false };
    let hashed = exe
        .file_stem()
        .and_then(|s| s.to_str())
        .and_then(|s| s.rsplit_once('-'))
        .is_some_and(|(_, h)| hex16(h));
    if !hashed {
        return false;
    }
    let parent = exe.parent();
    if name(parent) == Some("deps") {
        return true;
    }
    let hash_dir = parent.and_then(Path::parent);
    name(parent) == Some("out")
        && name(hash_dir).is_some_and(hex16)
        && name(hash_dir.and_then(Path::parent).and_then(Path::parent)) == Some("build")
}

#[cfg(test)]
mod tests {
    use super::running_in_a_test_binary;
    use std::path::Path;

    #[test]
    fn both_cargo_test_layouts_are_recognised() {
        assert!(running_in_a_test_binary(Some(Path::new(
            "/x/target/debug/deps/qb_platform-0123456789abcdef"
        ))));
        assert!(running_in_a_test_binary(Some(Path::new(
            "/x/target/debug/build/qb-platform/0123456789abcdef/out/qb_platform-0123456789abcdef"
        ))));
        for p in [
            "/Applications/QB Gate.app/Contents/MacOS/qb-gate",
            "/x/target/debug/qb-gate",
            "/x/target/debug/build/qb-platform/notahash/out/qb_platform-0123456789abcdef",
            "/x/target/debug/build/qb-platform-0123456789abcdef/build-script-build",
        ] {
            assert!(!running_in_a_test_binary(Some(Path::new(p))), "{p}");
        }
        assert!(!running_in_a_test_binary(None));
    }
}
