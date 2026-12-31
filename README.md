# Niuterm

[简体中文](README.md) | [English](README.en.md)

飞牛 fnOS 原生 SSH 终端 · Vue 3 + Rust/russh/tokio · WebSocket + PTY · 双架构 FPK

> Native SSH terminal for fnOS, built with Vue 3, Rust, `russh` and `tokio`.

![Niuterm 实际界面](docs/images/main.png)

## 文档

| 文档                             | 内容                                                          |
| -------------------------------- | ------------------------------------------------------------- |
| [文档索引](docs/README.md)       | 全部文档入口与项目速览                                        |
| [用户指南](docs/user-guide.md)   | 安装、连接管理、认证、终端操作、快捷键、导入导出、卸载        |
| [架构设计](docs/architecture.md) | 链路、模块、HTTP / WebSocket 接口、协议消息、持久化文件       |
| [安全模型](docs/security.md)     | 鉴权链、主机指纹、凭据加密、会话治理、数据清理                |
| [构建与发布](docs/build.md)      | 本地开发、检查脚本、Linux / Windows 打包、版本管理、CI 与验收 |
| [贡献指南](CONTRIBUTING.md)      | 开发约定、提交规范、PR 流程                                   |
| [安全策略](SECURITY.md)          | 漏洞私下报告方式                                              |
| [变更日志](CHANGELOG.md)         | 版本历史                                                      |
| [English README](README.en.md)   | English project overview, features, architecture and security |

## 特性

- **纯 Rust SSH 客户端**：由 `russh` 直接实现 SSH 协议，不依赖系统 `ssh` 二进制；支持主机指纹确认（TOFU）、密码与键盘交互认证、SSH 私钥认证（OpenSSH / PEM / PPK，含口令私钥）、窗口尺寸同步、保活与背压。
- **fnOS 网关接入**：仅监听 Unix Socket，通过 `SO_PEERCRED` + 用户身份 Header（`X-Trim-Userid` / `X-Trim-Username` / `X-Trim-Isadmin`）校验登录态，所有 fnOS 用户可用，无额外 TCP 端口，服务以独立应用账户运行、拒绝 root。
- **离线前端**：Vue 3 + Vite + `@xterm/xterm` + Pinia 自研界面，构建产物为纯静态文件，打包进 `niuterm/app/ui/`，由后端经网关托管，无外部 CDN。
- **多标签终端**：最多 6 个并行标签、连接配置搜索/排序/编辑/重命名/锁定/删除、按单台主机清除已保存指纹、JSON 配置导入导出（不含密码与密钥，合并去重，≤64 KiB / ≤30 条）、终端内容导出、搜索、复制粘贴、中文输入、移动端快捷键栏、浅深色主题、窄屏适配。
- **多语言界面**：简体中文、繁體中文、English，语言与主题选择保存在浏览器本地；后端错误文本本地化显示。
- **连接配置服务端持久化**：按 fnOS 用户名隔离保存在应用数据目录 `${TRIM_PKGVAR}/users/{username}/`（目录 0700）；`connections.json` 仅存主机/端口/用户名/认证方式等元数据；可选保存密码或 SSH 私钥及口令，保存在 `credentials.json`，以 AES-256-GCM 加密（随机 nonce，AAD 绑定用户 UID 与连接 ID），每用户独立 32 字节密钥存 `credentials.key`，主机指纹存 `known_hosts`，文件权限 0600；前端不回显已保存凭据，换浏览器或电脑登录同一账号即可恢复。
- **会话治理**：并发上限、输入输出限流、空闲与寿命超时、登录态租约、优雅回收；凭据不写日志、不自动开启 SSH、不默认提权。
- **双架构 FPK**：面向 fnOS 应用中心手动安装，提供 x86_64 与 ARM64 安装包。
- **升级自动迁移**：旧版全局 `${TRIM_PKGVAR}` 中按 UID 保存的连接配置与加密凭据在用户首次访问时懒迁移到 `${TRIM_PKGVAR}/users/{username}/`，凭据用每用户新密钥重新加密，迁移完成后清理旧文件与旧全局密钥；旧全局 `known_hosts` 仅迁移给管理员用户并在迁移后删除。
- **卸载可选删除数据**：卸载向导可选择保留数据（默认，重装后可恢复连接配置与主机指纹）或删除全部应用数据（不可恢复）。

## 状态

当前为 **1.3.0**（新增按 fnOS 用户隔离存储、旧版数据自动迁移、系统语言跟随、禁用保存密码版不保存任何凭据与 WebSocket 升级仅认一次性 token）：网关鉴权、TOFU 主机指纹、密码 / SSH 密钥 / 键盘交互认证、凭据加密保存、russh PTY + Shell 通道、WebSocket 双向桥接、令牌桶限流与租约/超时治理、Vue 3 多标签终端与连接管理、多语言与浅深色主题、静态资源经 Unix Socket 托管、x86_64 / aarch64 静态 musl 二进制与双架构 FPK，以及 Linux / Windows 打包脚本。已在真机 fnOS 完成端到端验证，包括网关鉴权、SSH 密码与公钥认证、静态托管、安装/升级/重装/卸载脚本流程（卸载支持保留或删除数据）；WSL 本地 sshd 链路与生命周期验收同样通过。当前生成的是 `fnpack` 1.3.4 格式的 FPK，正式公开分发前需使用开发者证书签名。完整文档见 [docs/README.md](docs/README.md)，版本变更见 [CHANGELOG.md](CHANGELOG.md)。

## 目录结构

```text
.
├── src/                 Rust 后端（auth / gateway / protocol / session / store / ssh / diag）
├── frontend/            Vue 3 + Vite + @xterm/xterm + Pinia 前端源码
├── niuterm/             fnOS 标准应用包目录（manifest / app / cmd / config / wizard / 图标）
├── scripts/             前端构建、fnpack 下载、双架构 Linux 打包与 ELF 校验
├── scripts-win/         Windows 原生 FPK 构建脚本（PowerShell）
├── tests/               生命周期验收脚本
├── docs/                用户、架构、安全与构建文档，以及界面截图
└── .github/             CI / FPK 构建工作流、Issue 与 PR 模板
```

## 快速开始

### 环境要求

- Rust stable（推荐 `rustup` 管理）
- Node.js 20.19+ / 22.12+ 与 npm
- 构建 FPK 时：飞牛官方 `fnpack` 1.3.4、Linux / WSL 与 `zig`（作为 musl 交叉 C 编译器，`rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl`）

### 本地构建

```bash
# 前端：构建到 frontend/dist/（打包时复制进 niuterm/app/ui/）
cd frontend
npm ci
npm run build
cd ..

# 后端：检查与构建
cargo check
cargo build --release
```

### 打包 FPK

```bash
./scripts/check.sh
ZIG=/path/to/zig ./scripts/build-linux-musl.sh all   # x86 + arm 静态 musl 二进制
FNPACK=/path/to/fnpack ./scripts/build-fpk.sh x86
FNPACK=/path/to/fnpack ./scripts/build-fpk.sh arm
```

Windows 可使用 `scripts-win\build-fpk.ps1` 原生构建 x86 包。完整说明见 [docs/build.md](docs/build.md)。

产物为 `dist/Niuterm-<version>-x86.fpk` 与 `dist/Niuterm-<version>-arm.fpk`（未签名调试包），校验和写入 `dist/SHA256SUMS`。版本由 `VERSION`（x.y.z 或 x.y.z-r）控制。正式分发需导入开发者证书后去掉 `--nosign`；CI 配置 `FNPACK_KEY_B64` / `FNPACK_CERT_B64` Secrets 后会自动签名，详见 [docs/build.md](docs/build.md)。

## 架构概览

### 端到端链路

```text
浏览器 (Vue 3 + @xterm/xterm + Pinia)
  │  HTTPS + WebSocket  /app/niuterm
  ▼
fnOS 统一网关 ── SO_PEERCRED (UID/GID) + X-Trim-Userid + X-Trim-Username + X-Trim-Isadmin
  │  Unix Socket  ${TRIM_APPDEST}/app.sock (0600 / 0660 with trusted GID)
  ▼
niuterm 服务 (独立账户 niuterm，拒绝 root)
  ├─ auth       对端凭证、用户身份 Header、同源 Origin、60s 租约
  ├─ gateway    axum 托管 ui/ 静态资源、API 与 WebSocket
  ├─ protocol   WS 消息、seq/ACK 窗口、限流
  ├─ session    会话注册表、并发与速率限制、空闲/寿命超时、任务回收
  ├─ store      连接元数据与加密凭据的服务端持久化（按 fnOS 用户名隔离到应用数据目录）
  ├─ ssh        russh::client 主机指纹、认证、pty-req + shell、window-change
  └─ diag       结构化日志与诊断事件环
                        │
                        ▼
                 NAS sshd ──► 目标用户 Shell
```

### 模块职责

| 模块           | 职责                                                                                                                                                                                                                                                                                    |
| -------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `src/auth`     | `PeerCred` 读取与失败关闭校验中间件（含同源 Origin）；绝不通过放宽 Socket 权限或 root 运行绕过                                                                                                                                                                                          |
| `src/gateway`  | Unix Socket 上的 HTTP/1.1 服务（`.with_upgrades()` 保持 WS）；自动剥离网关前缀（`--base-path`，默认 `/app/niuterm`）、托管已安装 `ui/` 静态资源与 SPA fallback、`/ws` 双向桥接与租约/超时治理、`GET/PUT /api/connections`                                                               |
| `src/protocol` | 与前端 `frontend/src/types/protocol.ts` 一一对应的 WS 消息、目标校验与令牌桶限流                                                                                                                                                                                                        |
| `src/session`  | `SessionManager` 维护全局/每用户会话上限与取消令牌                                                                                                                                                                                                                                      |
| `src/store`    | 在应用数据目录 `${TRIM_PKGVAR}/users/{username}/` 中按 fnOS 用户名保存连接元数据（原子写入、0600、≤30 条、字段白名单）；可选保存的密码 / SSH 私钥及口令以 AES-256-GCM 加密写入 `credentials.json`，每用户独立 32 字节密钥存 `credentials.key`（均 0600；目录 0700）；凭据输入字段只写不读、不回传 |
| `src/ssh`      | `russh` 客户端 Handler（TOFU `known_hosts` 与密钥变更拒绝、密码 / SSH 私钥 / 键盘交互认证）、PTY/Shell 通道、窗口变更与背压（15s × 3 保活）                                                                                                                                             |
| `src/diag`     | 日志初始化与有界诊断事件环；禁止记录按键、密码、私钥、口令与终端输出                                                                                                                                                                                                                    |

### 前端与静态托管

前端由 Vue 3 + Vite + `@xterm/xterm` + Pinia 构建，产物先输出到 `frontend/dist/`，打包时复制进标准应用包 `niuterm/app/ui/`（随 FPK 分发，无外部 CDN）。后端通过同一 Unix Socket 托管这些静态文件：

- 网关前缀（`--base-path`，默认 `/app/niuterm`）在进入 axum Router 路由匹配前统一剥离，带前缀与不带前缀的 API/WS/静态路径均可用；带前缀的 API 不会误落到 SPA fallback
- `GET /app/niuterm/` → 已安装应用包内的 `ui/index.html`（网关已剥离前缀时直接 `GET /` 亦可）
- 未知非 API/WS 路径 → SPA fallback 到 `index.html`
- 带内容哈希的 `assets/*` 长缓存，`index.html` 不缓存
- 鉴权中间件在静态资源、API 与 WS 之前统一生效
- 前端为纯静态单页应用：多标签（≤6）、连接配置管理（搜索/排序/编辑/重命名/锁定/删除）、认证方式（密码 / SSH 密钥）与凭据输入、JSON 导入导出（≤64 KiB、≤30 条、合并去重、不含密码与密钥）、终端搜索/导出、复制粘贴、中文输入、移动端快捷键与浅深色主题
- 界面支持简体中文 / 繁體中文 / English 与浅色 / 深色主题，语言与主题保存在浏览器 `localStorage`；文案与后端错误本地化见 `frontend/src/i18n/`
- 连接配置通过 `/api/connections` 以服务端为唯一数据源持久化（按 fnOS 用户隔离），换浏览器/电脑可恢复；已保存凭据只以 `hasPassword` / `hasPrivateKey` 标记回传，输入框不回显明文；不再在浏览器 `localStorage` 保存连接配置或凭据，旧缓存键在加载时清理，卸载删除数据后不会从浏览器缓存回迁
- WS `Hello` 可携带一次性密码 / 私钥 / 口令；保存的连接仅按 `connectionId` 在服务端解析本用户凭据，并校验目标主机、端口与用户名一致；导入配置默认使用密码认证

### 安全模型

- 只监听 Unix Socket，无 TCP 终端端口；服务账户非 root。
- 所有请求校验 `SO_PEERCRED` 对端 UID（默认仅信任 UID 0，真机核实后可配置 GID）、纯数字 `X-Trim-Userid`、白名单 `X-Trim-Username`（拒绝路径穿越）与 `X-Trim-Isadmin: true/false`；WS 与续期校验同源 `Origin`；用户目录 `${TRIM_PKGVAR}/users/{username}/` 隔离。
- 页面 API 请求携带自定义 `X-Niuterm-Page: 1` 头（跨站请求会触发 CORS 预检而被拒绝），用于在网关改写 `Host`/`Origin` 时证明同源；WS 建连前先通过 `POST`/`GET /api/session` 换取 5 分钟有效、一次性、绑定 UID 的随机 token，经 `?token=` 随握手提交，避免网关改写 `Origin` 导致误拒。token 接口本身不依赖自定义头或改写后的 `Host`/`Origin`（响应无 CORS、跨站不可读，且仍需通过网关 `SO_PEERCRED` 与 `X-Trim-*` 校验），兼容网关剥离自定义请求头；前端取不到 token 时明确报错，不再发起无 token 的 WebSocket。
- 登录态租约 60s，每 20s 提醒前端续期，5s 重试；租约过期即回收会话。
- 主机指纹首次确认（TOFU），已知主机密钥变化拒绝。
- 凭据默认不保存；用户显式勾选保存后，密码或 SSH 私钥（含口令）以 AES-256-GCM 加密落盘，随机 nonce，AAD 绑定 fnOS UID 与连接 ID，主密钥与密文文件均为 0600、按用户与连接隔离；明文仅用于建立 SSH 会话，不写日志、不回传前端，导入导出白名单不含任何密码或密钥。
- 空闲 60 分钟（仅真实终端 I/O 刷新）、会话最大寿命 8 小时；全局/每用户 PTY 上限 12 / 6。

### 卸载与数据保留

- `wizard/uninstall` 收集 `wizard_data_action`：`keep`（默认）或 `delete`。
- `cmd/uninstall_init` 仅停止服务；`cmd/uninstall_callback` 仅在 `delete` 时清空 `${TRIM_PKGVAR}` 与 `${TRIM_PKGETC}` 内容（各用户 `connections.json`、`credentials.json`、`credentials.key`、`known_hosts`、日志等），保留 `keep` 时全部数据原样保留，重装后可恢复。
- 清理只删除 `${TRIM_PKGVAR}` 与 `${TRIM_PKGETC}` 下的内容，不删除系统管理的目录本身；路径为空、根目录或包含 `..` 时拒绝执行。

## 许可

本项目采用 [Apache-2.0](LICENSE) 开源，第三方依赖声明见 [NOTICE](NOTICE)。
