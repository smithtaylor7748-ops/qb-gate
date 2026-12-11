<!-- release-notes: 0.25.23 -->
<!-- zh -->

原来装法的 Claude 桌面端：门关着时，真正的程序文件（`app-<版本>\claude.exe`）也锁上了 —— 桌面端关着时上锁，开着时不动它、关了自动补上。直接双击它、或者绕过启动器起它，都起不来。不用管理员。

原来装法的桌面端升级改由面板来做：每天查一次官方在 winget 上公开的新版，有新版时「软件」页会出现「更新」按钮，点了就下载官方安装包、核对校验值和 Anthropic 签名、关掉桌面端、静默装好，再按门禁重新上锁。

<!-- en -->

Old-installer Claude Desktop: while the gate is closed, the real program file (`app-<version>\claude.exe`) is locked too. It is locked while Claude Desktop is closed, left alone while it runs, and locked again once it closes, so double-clicking it or starting it around the launcher no longer works. No administrator rights needed.

The panel now handles upgrades of the old-installer Claude Desktop: it checks the official versions on winget once a day, and when there is a new one the Software page shows an "Update" button that downloads the official installer, checks its hash and Anthropic signature, closes Claude Desktop, installs silently, and re-locks according to the gate.
