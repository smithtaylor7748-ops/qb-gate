<!-- release-notes: 0.25.22 -->
<!-- zh -->

新增「系统级执行锁」（设置 → 程序行为）：门关着时用 Windows 自带的应用控制在系统内核里拒绝一切 Anthropic 签名的程序 —— Claude 桌面端（新旧两种装法）、MSIX 版随包装的那个开机自启的系统服务、Claude Code，从哪儿打开都起不来；同时把那个服务改成不再开机自启。每次关门、开门需要一次管理员授权，要 Windows 11 22H2 及以上。默认关。

从 MSIX 版桌面端换回原来的装法后，面板现在会自动把账户目录接回去，不用重新登录。

<!-- en -->

New "system-level lock" (Settings → Program behavior): while the gate is closed, Windows' built-in App Control refuses every Anthropic-signed program in the kernel — Claude Desktop (both installers), the auto-start SYSTEM service that comes with the MSIX package, and Claude Code — whichever way they are opened; it also stops that service from starting at boot. Each close and open of the gate needs one administrator approval; Windows 11 22H2 or later is required. Off by default.

After switching Claude Desktop from the MSIX package back to the old installer, the panel now reconnects the account folder by itself, so you don't have to sign in again.
