<!-- release-notes: 0.25.18 -->
<!-- zh -->

修掉概览页与用量明细页每分钟把全部历史会话从头读一遍的问题：之前会话记录涨到几个 GB 后，面板缩到托盘里也会每分钟整份重读，常驻吃 1–2 个 CPU 核心、反复涨落内存导致整机卡顿。现在后端按「路径 + 长度 + 修改时间」在内存里做增量缓存（不落盘），没变化的文件不再重读、新追加的转写只核对首尾锚点后接着读尾部，同时把 Claude 桌面端归属索引、Codex、反重力（含 WAL）全部纳入缓存并用独立互斥锁合并并发请求（不挡看门狗）。实测约 5.9 GB / 739 份转写下，热刷新读取 0 字节、耗时约 35 毫秒，统计结果与原来逐项一致。

前端三张概览页用量卡与用量明细页同步收口：上一轮没回来不再叠加发请求、请求期间禁用刷新按钮，面板最小化或缩到托盘时自动停止轮询，回到前台立刻刷新一次。

<!-- en -->

Fixed excessive CPU, memory churn, and cached disk read I/O caused by re-reading all local session transcripts from scratch every 60 seconds: backend usage scanners for Claude transcripts, Desktop session ownership index (`local_*.json`), Codex rollouts, and Antigravity SQLite databases (including WAL/journal files) now use a process-wide in-memory incremental cache (no disk cache) keyed by path, length, and modification time. Unchanged files require zero disk reads, appended `.jsonl` files resume incrementally after verifying 256-byte head and tail anchors (falling back to a full re-read on any mismatch, shrink, or rewrite), and concurrent scans serialize behind per-scanner locks without ever holding `operations::exclusive()`. On ~5.9 GB / 739 transcripts, warm scans read 0 bytes in ~35 ms while preserving exact counting parity.

All three overview usage cards and the `/usage` page now share a visibility-aware polling hook (`useVisiblePoll`) that prevents overlapping requests, disables/coalesces manual refreshes while in flight, pauses polling while the window is hidden or minimized to tray, and refreshes immediately upon returning to the foreground.
