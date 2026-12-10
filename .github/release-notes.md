<!-- release-notes: 0.25.20 -->
<!-- zh -->

修好 Claude 桌面端更新成 MSIX 版之后「对话存不下、关掉就从列表里消失、提示 Couldn't save this session」的问题。根子在面板：用过「桌面端跟着切账户」的机器上，`%APPDATA%\Claude` 是面板建的目录联结点，MSIX 版经这种联结点新建不了文件，会话和设置一条都存不下。现在桌面端是 MSIX 版时，面板把这个联结点挪进桌面端自己的包目录（指向不变、资料一个字节不动），切账户也改在那里切。面板启动时和从面板打开桌面端之前会自动挪一次；桌面端开着时不动 —— 装好这一版后关掉 Claude 桌面端，再从面板打开即可。之前没存下的对话，Claude Code 的转写还在，可以在桌面端「Help → Troubleshooting → Import Claude Code CLI Sessions」导回来。

顺带补齐 MSIX 版的其它几处：完全卸载桌面端改用卸载 MSIX 包；「软件」页搬盘说明改成到 Windows 设置里移动；新机器上 MSIX 版把资料放在包目录里时，用量与会话归属也读得到。

<!-- en -->

Fixed Claude Desktop (MSIX) failing to save conversations and settings ("Couldn't save this session"; new conversations vanish from the list after quitting) on machines where the panel switches the desktop's account profile. The panel used a directory junction at `%APPDATA%\Claude`; under the MSIX package's file-system virtualization, creating a new file through a junction made outside the package fails with "file already exists", and Claude Desktop saves everything by creating a `*.tmp` file and renaming it. When Claude Desktop is the MSIX package, the panel now places that junction in the package's private `LocalCache\Roaming\Claude` (same target, no profile data touched) and removes the old one, both on account switches and automatically at panel start-up and before launching the desktop from the panel (never while it is running — quit Claude Desktop once and reopen it from the panel). Conversations that were not saved still have their Claude Code transcripts and can be brought back with Help → Troubleshooting → Import Claude Code CLI Sessions in Claude Desktop.

Also for the MSIX package: full uninstall removes it with `Remove-AppxPackage`, the Software page points to Windows Settings for moving it to another drive, and usage and session ownership are read from the package's private folder when the desktop keeps its data there.
