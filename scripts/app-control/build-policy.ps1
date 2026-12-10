# 重编系统级执行锁的规则二进制（crates/qb-platform/assets/app-control/anthropic-deny.cip）。
# 要 ConfigCI 模块（Windows 专业版及以上自带）。只在改了 anthropic-deny.xml 之后跑。
#
# anthropic-deny.xml 是这样来的（2026-12-10）：
#   Copy-Item C:\Windows\schemas\CodeIntegrity\ExamplePolicies\AllowAll.xml base.xml
#   $r = New-CIPolicyRule -DriverFilePath <任意一个 Anthropic 签名的 exe> -Level Publisher -Deny
#   Merge-CIPolicy -PolicyPaths base.xml -Rules $r -OutputFilePath anthropic-deny.xml
#   Set-CIPolicyIdInfo -FilePath anthropic-deny.xml -ResetPolicyID -PolicyName 'QB Gate: block Anthropic-signed programs'
#   Set-CIPolicyVersion -FilePath anthropic-deny.xml -Version 10.0.0.1
# PolicyID 变了要同步改 crates/qb-platform/src/app_control.rs 的 POLICY_ID。
# ⛔ 只许拒用户态（SigningScenario 12）；驱动（131）一条都不许加。Disabled:Script Enforcement 不许去掉。
$ErrorActionPreference = 'Stop'
$dir = Join-Path $PSScriptRoot '..\..\crates\qb-platform\assets\app-control'
ConvertFrom-CIPolicy -XmlFilePath (Join-Path $dir 'anthropic-deny.xml') -BinaryFilePath (Join-Path $dir 'anthropic-deny.cip') | Out-Null
Write-Host 'anthropic-deny.cip 已重编'
