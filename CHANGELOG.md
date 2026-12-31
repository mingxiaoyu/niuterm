# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.3.0] - 2026-12-30

### Added

- 开放所有 fnOS 用户使用；连接配置、加密凭据、每用户独立密钥与主机指纹按 fnOS 用户名隔离存储到 `${TRIM_PKGVAR}/users/{username}/`，用户之间互相不可见。
- 旧版全局 `connections.json` / `credentials.json` 按 UID 在用户首次访问时懒迁移到个人目录，凭据使用新密钥重新加密，迁移完成后清理旧文件与旧全局密钥；旧全局 `known_hosts` 仅迁移给管理员用户并在迁移成功后删除。
- 前端界面语言默认跟随 fnOS 系统语言，用户手动选择后保持本地偏好。
- CI 增加生命周期验收脚本执行。

### Changed

- 禁用保存密码的版本（文件名不带 `-password-save`）不保存任何 SSH 凭据（磁盘或内存）：加载时清除已有持久化凭据，点击连接列表时弹窗选择认证方式（密码或 SSH 密钥）并输入一次性凭据，凭据仅用于当次 SSH 会话。
- WebSocket 升级改为只认 `/api/session` 签发的一次性 token（缺失或无效即拒绝），移除对 FN Connect 系统域名（`fnos.net`、`5ddd.com`）的同源放行白名单；同源校验不再依赖 `Origin`/`Host` 比对兜底 WebSocket，信任从"特定域名"收敛到"一次已鉴权的会话"。

### Fixed

- 旧版凭据文件为空时（如 `credentials.json` 的 `users` 为空对象），迁移后仍正确删除该文件。

## [1.2.0] - 2026-12-29

### Added

- 连接列表支持按单台主机清除已保存的 SSH 主机指纹（二次确认）；新增 `POST /api/host-keys/forget`，仅移除目标 `host:port` 的 `known_hosts` 记录并立即生效，下次连接重新走 TOFU 确认流程。
- 同步更新用户指南、安全模型与架构文档中的主机指纹清除说明。

## [1.1.0] - 2026-12-29

### Added

- 新增 Cargo feature `password-save`（默认启用）；可通过 `--no-default-features`、`NIUTERM_DISABLE_PASSWORD_SAVE=1` 或 `--no-password-save` 构建禁用保存 SSH 密码的版本。该版本加载时清除已有密码凭据，前端隐藏密码保存选项与已保存密码标记；SSH 私钥及口令仍可加密保存，一次性密码连接不受影响。
- Linux / Windows 打包脚本与 GitHub Actions 同时产出可保存密码版（`Niuterm-<version>-<platform>-password-save.fpk`）与禁用保存密码版（`Niuterm-<version>-<platform>.fpk`），CI 共构建 x86 / arm 4 个 FPK。
- 更新应用 manifest 描述，说明密码与私钥保存策略。

### Fixed

- `scripts/download-fnpack.sh` 将 fnpack 暴露到 `PATH`，修复签名步骤找不到 fnpack。

## [1.0.1] - 2026-12-28

### Changed

- 页脚版本号改为构建时读取 `VERSION` 文件，不再写死为旧版本号。
- 更新应用 manifest 描述，补充密码加密存储与用户间隔离说明。

## [1.0.0] - 2026-12-27

首个正式版本。

### Added

- Rust 后端：`russh::client::Handler`（TOFU `known_hosts` 存储与主机密钥变更拒绝、密码 / SSH 公钥 / 键盘交互认证）、PTY + Shell 通道、窗口变更与背压（15s × 3 保活）。
- SSH 公钥认证：支持 OpenSSH / PEM / PPK 私钥，支持未加密与带口令私钥；RSA 使用服务端协商的签名哈希；未保存口令时通过终端认证提示输入。
- `/ws` 会话桥接：Hello 目标校验、认证提示 / 响应、输入输出双向转发、seq / ACK 窗口、令牌桶限流、60s 登录态租约、空闲 / 寿命超时与会话取消回收。
- 全路由失败关闭鉴权中间件（`SO_PEERCRED` + `X-Trim-Userid` + `X-Trim-Isadmin` + 同源 `Origin` / `Sec-Fetch-Site`，兼容网关剥离 Host 端口与 FN Connect 域名）；页面请求 `X-Niuterm-Page` 标记；`/api/session` 颁发 5 分钟有效、一次性、绑定 UID 的 WebSocket token。
- 网关 `--base-path`（默认 `/app/niuterm`）在进入 axum Router 前统一剥离，带前缀与不带前缀的静态资源、API 与 WebSocket 路径均可用；`assets/*` 长缓存、`index.html` 不缓存、未知路径 SPA fallback。
- 连接配置服务端持久化：按 fnOS 用户隔离保存到 `${TRIM_PKGVAR}/connections.json`（仅元数据、原子写入、0600、≤30 条、字段白名单）；可选保存的密码 / SSH 私钥及口令以 AES-256-GCM 加密写入 `${TRIM_PKGVAR}/credentials.json`，随机 32 字节密钥存 `${TRIM_PKGVAR}/credentials.key`（均 0600，随机 nonce，AAD 绑定 UID 与连接 ID）；凭据输入字段只写不读、不回传前端。
- 前端：Vue 3 + Vite + `@xterm/xterm` + Pinia 自研界面与重设计 UI，多标签终端（最多 6 个并行标签）、连接配置增删改查 / 搜索 / 排序 / 编辑 / 重命名 / 锁定 / 删除、认证方式（密码 / SSH 密钥）与凭据输入、保存 / 清除已保存凭据、WebSocket 桥接、认证与主机指纹交互提示、尺寸同步、租约续期与关闭提示。
- 前端：连接配置 JSON 导入导出（仅 JSON、≤64 KiB、≤30 条、合并去重、锁定项不被覆盖、不含密码与密钥，导入默认密码认证）、终端内容导出、终端内搜索。
- 前端：复制粘贴（含剪贴板不可用时的粘贴输入框降级）、移动端快捷键栏（Esc / Tab / Ctrl+C / Ctrl+D / Ctrl+L / 方向键）、中文输入法兼容、浅色 / 深色主题持久化、窄屏抽屉式连接列表与响应式布局。
- 多语言界面：简体中文、繁體中文与 English 文案，输入法语言自动检测并持久化，后端错误与关闭原因本地化显示；顶栏显示当前活动连接别名。
- 前后端一致的目标校验（IPv4 / IPv6 / 域名 / 数字开头用户名，拒绝 `host:port` 与 `user@host` 混写）。
- 会话治理：全局 / 每用户 PTY 上限 12 / 6、输入输出令牌桶限流、空闲 60 分钟（仅真实终端 I/O 刷新）、最大寿命 8 小时、任务取消回收。
- fnOS 标准应用包目录 `niuterm/`（`manifest`、`app/ui/config` 与图标、`config/privilege`、`config/resource`、`cmd/*`、`wizard/`），前端构建产物由 `frontend/dist/` 汇入 `niuterm/app/ui/`。
- 卸载向导 `wizard/uninstall` 支持选择保留数据（默认）或删除数据；`cmd/uninstall_callback` 仅在 `wizard_data_action=delete` 时清空 `${TRIM_PKGVAR}` 内容，保留时重装后可恢复连接配置、凭据与主机指纹。
- 打包脚本：`scripts/build-linux-musl.sh` 使用 zig 作为 C 交叉编译器编译 `x86_64-unknown-linux-musl` 与 `aarch64-unknown-linux-musl` 静态二进制；`scripts/check-elf.sh` 校验 ELF 架构与静态链接；`scripts/build-fpk.sh` 调用 fnpack 1.3.4 生成双架构 FPK；`scripts/download-fnpack.sh` 下载并校验 fnpack。
- Windows 原生 FPK 构建脚本 `scripts-win/build-fpk.ps1`（自动下载 zig、cargo-zigbuild、fnpack 并修复打包权限）。
- 生命周期脚本使用 `TRIM_APPDEST` / `TRIM_PKGVAR` / `TRIM_TEMP_LOGFILE` 等标准环境变量，入口 ID 统一为 `niuterm.main`。
- 质控与文档：Prettier 格式化检查、CI 与 FPK 构建工作流、生命周期验收脚本、完整 `docs/` 文档与界面截图，初始化 Apache-2.0 开源仓库结构、Issue 与 PR 模板。

### Changed

- 连接配置以服务端为唯一数据源，移除浏览器 `localStorage` 中的连接配置缓存并在加载时清理旧缓存键，卸载删除数据后不会从浏览器缓存回迁。
- 网关前缀在路由前剥离，修复带前缀 API / WS 请求落入 SPA fallback 返回 HTML 的问题。
- 安装前停止旧服务、安装 / 升级后重启服务，修复覆盖安装后旧进程仍运行的问题。
- 更新 README、CHANGELOG 与 `docs/` 文档以匹配 v1.0.0。

[1.0.0]: https://github.com/mingxiaoyu/niuterm/releases/tag/v1.0.0
[1.0.1]: https://github.com/mingxiaoyu/niuterm/releases/tag/v1.0.1
[1.1.0]: https://github.com/mingxiaoyu/niuterm/releases/tag/v1.1.0
[1.2.0]: https://github.com/mingxiaoyu/niuterm/releases/tag/v1.2.0
[1.3.0]: https://github.com/mingxiaoyu/niuterm/releases/tag/v1.3.0
