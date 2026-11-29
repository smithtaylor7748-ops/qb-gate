<!-- release-notes: 0.25.17 -->
<!-- zh -->

反重力（Hub）可以一个账户一份登录了：每个反重力账户都存一份自己的 Hub 登录，从面板启动 Hub 时换上当前账户那份；新建的账户第一次起 Hub 是登录页，登完就记在这个账户名下，别的账户的登录原样保留。账户行上多了「Hub」徽标，没登录的点一下就用这个账户起 Hub。升级前那份登录认不出是哪个账户的会显示成「未归属」，可以一键归到当前账户，不会丢。

浏览器助手跟着面板的 IP 锁走了：「IP 锁 → 门禁范围」新增「浏览器也归门禁管」（默认开），已配对的浏览器自己开启保护，不用再到浏览器里点；白名单内换 IP 不再拦，换到白名单外、查不到或面板没开才拦，回到白名单内自动恢复。更新后请在 Chrome 扩展页把「QB Gate 浏览器助手」刷新一下（插件 0.2.1）。

<!-- en -->

Antigravity (Hub) now keeps one sign-in per account: each Antigravity account stores its own Hub sign-in, swapped in when you launch the Hub from the panel. A new account opens the Hub at the sign-in screen the first time and keeps that sign-in afterwards; other accounts keep theirs. Account rows have a "Hub" badge — click it while signed out to launch the Hub with that account. A sign-in from before the upgrade that can't be matched to an account shows as "unassigned" and can be assigned to the current account with one click.

The browser helper follows the panel's IP lock: "IP lock → Gate scope" has a new "Browser also under the gate" switch (on by default). Paired browsers turn protection on by themselves; switching between allowlisted IPs no longer blocks, while leaving the allowlist, an unverifiable exit or a closed panel still does, and it recovers by itself. After updating, reload "QB Gate 浏览器助手" on Chrome's extensions page (extension 0.2.1).
