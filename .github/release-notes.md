<!-- release-notes: 0.25.19 -->
<!-- zh -->

修好 Claude 桌面端更新成 MSIX 版之后点「启动」报「找不到启动存根」的问题。官方桌面端这次更新把安装方式换成了 MSIX 包，原来的 `%LOCALAPPDATA%\AnthropicClaude` 整个删掉了；现在面板会自动从系统的应用包登记里找到 MSIX 版，经它自带的启动入口打开（跟从开始菜单打开一样），起之前照样先验出口 IP。原来的装法照旧支持。

MSIX 版的程序文件归系统管，面板没法再给它「上锁」防止绕过面板直接打开。补位的办法：只要 Claude 桌面端开着，看门狗就按你在 IP 锁里设的巡检间隔核出口 IP，不对就关掉，从开始菜单直接打开的也一样；IP 正常时什么都不动。

<!-- en -->

Fixed "cannot find the Claude Desktop launcher stub" after Claude Desktop updated itself to the MSIX package: the old Squirrel install under `%LOCALAPPDATA%\AnthropicClaude` is removed by that update. The panel now locates the MSIX package through the system package registry (publisher Anthropic; package name, version and alias are read from the manifest, nothing is hard-coded) and launches it through its app execution alias, so it gets package identity like a Start menu launch while still inheriting the panel's environment and job. Squirrel installs keep working as before.

MSIX files cannot be execution-locked, so the watchdog now checks the exit IP whenever a Claude Desktop process is running, even when the gate was never opened (for example after starting Claude from the Start menu), at the inspection interval you set in IP Lock, and closes it through the normal gate shutdown if the IP does not pass. A passing check changes nothing and never reopens the gate.
