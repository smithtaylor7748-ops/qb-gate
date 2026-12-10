<!-- release-notes: 0.25.21 -->
<!-- zh -->

MSIX 版 Claude 桌面端也锁得住了：官方新装法的程序文件归系统管，不能像原来那样加锁，门关着时从开始菜单照样打得开。现在门关着时，从开始菜单、任务栏、桌面快捷方式、claude:// 链接或开机自启打开桌面端，会被面板拦下并提示你在面板里点「启动」（会先核对出口 IP）；门开着时一切照常。从终端直接敲命令打开的拦不住，仍由看门狗按巡检间隔核 IP 兜底。不需要管理员权限，卸载 QB Gate 时会自动撤掉。

如果你是从 0.25.19 之前升上来的：上一版修好了 MSIX 版桌面端「对话存不下」的问题，装好后关掉 Claude 桌面端、从面板打开一次即可生效。

<!-- en -->

Claude Desktop's MSIX package can now be locked too. Its program files belong to Windows and can't be locked the old way, so it could be opened from the Start menu while the gate was closed. Now, while the gate is closed, opening Claude Desktop from the Start menu, taskbar, a desktop shortcut, a claude:// link or sign-in startup is stopped by the panel, which asks you to press "Launch" in the panel (the exit IP is checked first); with the gate open everything works as usual. Typing its command in a terminal is not intercepted; the watchdog still checks the IP at the patrol interval for that case. No administrator rights are needed, and uninstalling QB Gate removes the interception.

Coming from a version before 0.25.20: the previous release fixed Claude Desktop (MSIX) failing to save conversations — quit Claude Desktop and open it once from the panel after updating.
