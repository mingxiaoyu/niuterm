# 架构设计

## 总览

Niuterm 是运行在飞牛 fnOS 上的原生 SSH 终端：Rust 后端 + 纯静态 Vue 3 前端，通过 fnOS 统一网关访问，不开放额外 TCP 端口。

```text
浏览器 (Vue 3 + xterm + Pinia)
  │  HTTPS + WebSocket  /app/niuterm
  ▼
fnOS 统一网关 ── SO_PEERCRED + X-Trim-Userid / Username / Isadmin
  │  Unix Socket  ${TRIM_APPDEST}/app.sock (0600 / 0660 with trusted GID)
  ▼
niuterm 服务 (独立账户 niuterm，拒绝 root)
  ├─ auth       对端凭证、身份 Header、同源校验、一次性 WS token
  ├─ gateway    axum 托管 ui/ 静态资源、API 与 WebSocket
  ├─ protocol   WS 消息、seq/ACK、目标校验与令牌桶限流
  ├─ session    会话注册表、并发上限、超时与任务回收
  ├─ store      连接配置与加密凭据（按 fnOS 用户隔离）
  ├─ ssh        russh：主机指纹、认证、PTY/Shell、窗口变更
  └─ diag       结构化日志与诊断事件环
                        │
                        ▼
                 NAS sshd ──► 目标用户 Shell
```

## 技术栈与目录

| 层   | 技术                                                                         |
| ---- | ---------------------------------------------------------------------------- |
| 后端 | Rust 2024（MSRV 1.89）、tokio、axum 0.8、russh 0.67、aes-gcm                  |
| 前端 | Vue 3、Vite、TypeScript、`@xterm/xterm`、Pinia                               |
| 打包 | fnpack 1.3.4、zig（musl 交叉编译）、静态二进制、双架构 FPK                   |
| 质量 | cargo fmt / clippy / test、Prettier、tsc、生命周期验收脚本                   |

```text
src/         Rust 后端（auth / gateway / protocol / session / store / ssh / diag）
frontend/    Vue 3 前端源码
niuterm/     fnOS 应用包（manifest / app / cmd / config / wizard / 图标）
scripts/     Linux 构建、fnpack 下载、双架构打包、ELF 校验、版本同步
scripts-win/ Windows FPK 构建脚本
tests/       FPK 生命周期验收脚本
docs/        项目文档与界面截图
```

## 后端模块

| 模块           | 职责                                                                                                       |
| -------------- | ---------------------------------------------------------------------------------------------------------- |
| `src/config`   | CLI 参数：Socket / UI / 数据目录、`--base-path`、信任网关 UID/GID、租约与超时、额外 Origin。                |
| `src/auth`     | 失败关闭鉴权中间件：`SO_PEERCRED`、`X-Trim-*` 校验、同源 Origin / Sec-Fetch-Site，兼容网关改写；WS 升级只认一次性 token。详见 [安全模型](security.md)。 |
| `src/gateway`  | Unix Socket HTTP/1.1（WS 升级保活）；路由前剥离网关前缀；托管 `ui/` 与 SPA fallback；`/ws` 与 `/api/*`。     |
| `src/protocol` | WS 消息定义（与 `frontend/src/types/protocol.ts` 一致）、目标校验、限额与令牌桶。                           |
| `src/session`  | 全局 / 每用户会话上限与取消令牌。                                                                          |
| `src/store`    | `${TRIM_PKGVAR}/users/${username}/` 下的连接元数据与加密凭据；目录 0700、文件 0600、原子写入、≤30 条。      |
| `src/ssh`      | russh 客户端：TOFU `known_hosts`、密码 / 公钥 / 键盘交互认证、私钥解析、PTY/Shell、保活。                   |
| `src/diag`     | 日志与诊断事件环；不记录按键、密码、私钥、终端输出。                                                       |
| `src/main`     | 绑定 Socket、设置权限（0600 / 0660）、读取 `SO_PEERCRED`、SIGTERM 优雅退出。                               |

## 运行时配置

| 参数 / 环境变量                  | 默认值         | 说明                                             |
| -------------------------------- | -------------- | ------------------------------------------------ |
| `--socket-path`                  | `app.sock`     | 与网关共享的 Unix Socket                         |
| `--ui-dir`                       | `ui`           | 静态前端目录                                     |
| `--data-dir`                     | `app/var`      | 数据目录（安装后为 `${TRIM_PKGVAR}`）            |
| `--config-dir`                   | `app/etc`      | 配置目录（`${TRIM_PKGETC}`，兼容旧版密钥）       |
| `--base-path`                    | `/app/niuterm` | 网关 URL 前缀，带 / 不带前缀请求均可用           |
| `--trusted-gateway-uid`          | `0`            | 受信任网关 UID（`NIUTERM_TRUSTED_GATEWAY_UID`）  |
| `--trusted-gateway-gid`          | 未设置         | 设置后 Socket 为 `0660`，否则 `0600`             |
| `--lease-seconds`                | `60`           | 登录态租约（秒）                                 |
| `--idle-timeout-minutes`         | `60`           | 空闲超时（分钟，仅真实终端 I/O 刷新）            |
| `--max-session-hours`            | `8`            | 会话最大寿命（小时）                             |
| `--allowed-origins` / `NIUTERM_ALLOWED_ORIGINS` | 空 | 额外信任 Origin（逗号分隔，合并生效）     |

## HTTP / WebSocket 接口

全部路径经过鉴权中间件（`/api/session` 有额外豁免），网关前缀在路由前剥离。

| 方法与路径                   | 说明                                                                        |
| ---------------------------- | --------------------------------------------------------------------------- |
| `GET /api/health`            | 返回 `ok`                                                                   |
| `GET/POST /api/session`      | 签发 5 分钟一次性 WS token（绑定 UID）：`{"token":"<hex>"}`；`no-store`      |
| `GET/PUT /api/connections`   | 读取 / 整体替换当前用户的连接列表；可附带一次性凭据写入字段；`no-store`     |
| `POST /api/host-keys/forget` | 清除单台主机指纹：`{"host","port"}` → `{"target","cleared"}`                 |
| `GET /ws?token=<token>`      | WebSocket 握手；必须携带 `/api/session` 换取的 token，校验 UID 一致，缺失即拒绝 |
| 其他路径                     | SPA fallback 到 `ui/index.html`；`assets/*` 长缓存，`index.html` 不缓存      |

连接配置对象含 `id`、`name`、`host`、`port`、`username`、`authMethod`、`hasPassword`、`hasPrivateKey`、`locked`、时间戳。`PUT` 可附加只写字段 `password`、`privateKey`、`keyPassphrase`、`clearCredential`，不回传、不落 `connections.json`。

导入 / 导出格式 `niuterm.connections` v1，仅白名单字段（不含凭据），≤64 KiB、≤30 条、合并去重。

## WebSocket 协议

与 `src/protocol/mod.rs`、`frontend/src/types/protocol.ts` 保持一致。

| 客户端 → 服务端            | 字段                                                                 |
| -------------------------- | -------------------------------------------------------------------- |
| `hello`                    | `host`、`port`、`username`、`cols/rows/px_w/px_h`；可选连接配置与凭据 |
| `input` / `ack` / `resize` | `bytes` / `seq` / 尺寸                                               |
| `auth_response` / `renew`  | `value` / 无字段                                                     |

| 服务端 → 客户端            | 字段                            |
| -------------------------- | ------------------------------- |
| `ready` / `output`         | `session_id` / `seq` + `bytes`  |
| `auth_prompt` / `keepalive` / `close` | `prompt`+`echo` / `renew_hint` / `reason` |

主要限额：单输入帧 16 KiB；输入 64 KiB/s（突发 128 KiB）、输出 1 MiB/s（突发 2 MiB）；ACK 窗口 128 KiB；认证响应 4 KiB、私钥 32 KiB；全局 / 每用户 PTY 12 / 6；标签页 6；保存连接 30。

## 前端结构

纯静态 SPA，产物打包进 `niuterm/app/ui/`，由后端经 Unix Socket 托管，无外部 CDN。`App.vue` 主布局；`ConnectionManager.vue` 连接管理；`TerminalPane.vue` 终端与 WS；`stores/` 状态与服务端同步；`i18n/` 三语；`utils/` API、导入导出、目标校验。

## 持久化文件

个人数据位于 `${TRIM_PKGVAR}/users/${username}/`（目录 0700，用户名白名单校验）：

| 文件                                | 内容                                          |
| ----------------------------------- | --------------------------------------------- |
| `connections.json` / `credentials.json` / `credentials.key` | 连接元数据 / 凭据密文 / 每用户密钥（均 0600） |
| `known_hosts`                       | TOFU 主机指纹                                 |
| `${TRIM_PKGVAR}/niuterm.log` / `.pid` | 服务日志（5 MiB 轮转）/ PID                |

旧版全局数据在用户首次访问时按 UID 懒迁移并重新加密，完成后清理旧文件；旧全局 `known_hosts` 仅管理员继承。

## 会话治理

租约 60 秒（20 秒提示续期），空闲 60 分钟、最大寿命 8 小时；SSH 保活 15s × 3；会话经取消令牌统一回收。

## fnOS 应用包

`manifest` 声明元数据与入口 `niuterm.main`；`app/ui/config` 声明 `gatewayPrefix: /app/niuterm`、`gatewaySocket: app.sock`（见 [统一网关接入](gateway.md)）；`config/privilege` 为 `run-as: package`；`cmd/` 为服务控制与生命周期回调；`wizard/uninstall` 提供数据保留选项。安装后 `${TRIM_APPDEST}` 放二进制、UI 与 `app.sock`，`${TRIM_PKGVAR}` 放日志、PID 与用户数据。
