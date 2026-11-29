import { useEffect } from "react";
import { usePlatform } from "../lib/platform";

export default function PlatformNotice() {
  const platform = usePlatform();
  // 只给 macOS 打标记：Mac 线的几处排版修正挂在 `:root[data-platform="macos"]` 下，
  // Windows 不打标记，样式跟并线前一样。
  const mac = platform?.os === "macos";
  useEffect(() => {
    if (mac) document.documentElement.dataset.platform = "macos";
    else delete document.documentElement.dataset.platform;
  }, [mac]);
  if (platform?.os !== "macos") return null;
  return (
    <p className="notice notice--warn mb-3" role="note">
      macOS 版：从面板启动的受管会话会检查出口 IP，并由看门狗监督。 从 Finder
      或其他终端自行启动的软件不经过启动前检查，但门禁失效时，看门狗仍可能关闭检测到的官方进程。
      本版不提供系统执行锁、Windows 防火墙或注册表修复。
    </p>
  );
}
