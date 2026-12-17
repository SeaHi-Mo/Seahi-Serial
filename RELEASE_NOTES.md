## v0.6.4

本版让运行中的程序更早发现并提示新版本，同时修正更新检查在 GitHub API 返回非 2xx 时给出错误提示不准确的问题。

### 🔧 修复

**1. 更新检测更及时**

- 更新检查的轮询间隔从 10 分钟缩短到 3 分钟。
- 窗口重新获得焦点或从最小化恢复显示时立即检查一次，不用等下一轮定时器。
- 同一时间只允许一个检查在途，聚焦与定时器同时触发不会并发重复请求。
- `check_update` 成功后写入一条调试日志（current / latest / has_update），便于确认检查确实跑过。

**2. 正确区分网络失败与 GitHub API 错误**

- 之前 GitHub API 返回 403 等非 2xx 时会统一报成「无法连接 GitHub，请检查网络」。现在会如实报告「GitHub API 返回错误状态码: …」，方便判断是网络问题还是限流等原因。

### 📦 安装说明

- 安装包未做代码签名，Windows SmartScreen 可能提示「未知发布者」，属未签名程序的正常提示。
- 校验方式见 [代码签名与安装说明](https://github.com/SeaHi-Mo/Seahi-Serial/blob/main/doc/SIGNING.md)：Release 附带 `SHA256SUMS.txt` 与 cosign keyless 签名（`.sigstore.json`）。
