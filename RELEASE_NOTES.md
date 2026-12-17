## v0.6.5

本版修复 usbipd-win 5.3 下 WSL 端口映射失败、甚至把设备 4-3 映射成 4-2 的问题，并同步更新 WSL 指南。

### 🔧 修复

**1. 映射按 BUSID 寻址，不再依赖 COM 名**

- usbipd-win 5.3 的 `usbipd list` 里 CH343 的 COM 后缀可能是过期或重号的（实机实际为 COM16，输出却写 COM9，与另一台设备同号）。旧逻辑用 COM 名去 `usbipd list` 反查 busid，会命中错误的设备（点 4-3 却映射 4-2）。
- 手动映射与自动映射现在都把当前设备的 BUSID 直接交给后端，不再经过 COM 名反查。

**2. 适配 usbipd-win 5.3 的 attach 参数**

- 5.3 把 `--distribution <名称>` 改为 `--wsl <名称>`，旧参数会直接被拒。程序根据 `usbipd attach --help` 自动选择新/旧写法，旧版 usbipd 继续使用 `--distribution`。
- 普通权限直连与 UAC 提权脚本两条路径都已同步。

**3. 只读 usbipd list 的 Connected 段**

- 5.3 的 `usbipd list` 多了 `Persisted:` 段（历史 GUID 行，里面也有旧设备的 COM 名）。按 COM 名匹配时可能先命中这些行，导致「无法解析 COM14 的 busid」。现在解析和反查都只看 Connected 段。

**4. 设备表显示 Windows 的真实 COM 口**

- 未映射时通过 `usbipd state` 的 InstanceId 对照 Windows 当前端口表，纠正 usbipd 输出里过期/重号的 COM 后缀（CH343 显示 COM16 而不是 list 里错误的 COM9）；映射前停止监控与授权窗口显示也用到正确的端口。

### 📦 安装说明

- 安装包未做代码签名，Windows SmartScreen 可能提示「未知发布者」，属未签名程序的正常提示。
- 校验方式见 [代码签名与安装说明](https://github.com/SeaHi-Mo/Seahi-Serial/blob/main/doc/SIGNING.md)：Release 附带 `SHA256SUMS.txt` 与 cosign keyless 签名（`.sigstore.json`）。
