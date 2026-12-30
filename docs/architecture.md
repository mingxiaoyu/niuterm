# 架构设计

## 总览

Niuterm 是运行在飞牛 fnOS 上的原生 SSH 终端应用，由 Rust 后端与纯静态 Vue 3 前端组成，通过 fnOS 统一网关访问，不开放额外 TCP 端口。

```text
浏览器 (Vue 3 + Vite + @xterm/xterm + Pinia)
  │  HTTPS + WebSocket  /app/niuterm
  ▼
fnOS 统一网关 ── SO_PEERCRED (UID/GID) + X-Trim-Userid + X-Trim-Username + X-Trim-Isadmin
  │  Unix Socket  ${TRIM_APPDEST}/app.sock (0600 / 0660 with trusted GID)
  ▼
niuterm 服务 (独立账户 niuterm，拒绝 root)
  ├─ auth       对端凭证、用户身份 Header、同源 Origin、一次性 WS token
  ├─ gateway    axum 托管 ui/ 静态资源、API 与 WebSocket
  ├─ protocol   WS 消息、seq/ACK 窗口、目标校验与令牌桶限流
  ├─ session    会话注册表、并发与速率限制、空闲/寿命超时、任务回收
  ├─ store      连接元数据与加密凭据的服务端持久化（按 fnOS 用户名隔离到应用数据目录）
  ├─ ssh        russh::client 主机指纹、认证、pty-req + shell、window-change
  └─ diag       结构化日志与有界诊断事件环
                        │
                        ▼
                 NAS sshd ──► 目标用户 Shell
```

## 技术栈

| 层   | 技术                                                                         |
| ---- | ---------------------------------------------------------------------------- |
| 后端 | Rust 2024 edition（MSRV 1.89）、tokio、axum 0.8、russh 0.67、aes-gcm         |
| 前端 | Vue 3、Vite 8、TypeScript 7、`@xterm/xterm` 6、Pinia 4                       |
| 打包 | fnpack 1.3.4、zig（musl C 交叉编译器）、静态 musl 二进制、双架构 FPK         |
| 质量 | cargo fmt / clippy / test、Prettier、tsc（content mapper）、生命周期验收脚本 |

## 目录结构

```text
.
├── src/                 Rust 后端（auth / gateway / protocol / session / store / ssh / diag）
├── frontend/            Vue 3 + Vite + @xterm/xterm + Pinia 前端源码
├── niuterm/             fnOS 标准应用包目录（manifest / app / cmd / config / wizard / 图标）
├── scripts/             Linux 构建、fnpack 下载、双架构打包、ELF 校验、版本同步
├── scripts-win/         Windows 原生 FPK 构建脚本（PowerShell）
├── tests/               FPK 生命周期验收脚本
├── docs/                项目文档与界面截图
└── .github/             CI / FPK 构建工作流、Issue 与 PR 模板
```

## 后端模块

| 模块           | 职责                                                                                                                                                                                                                                                       |
| -------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `src/config`   | CLI 参数解析（Socket 路径、UI 目录、数据目录、`--base-path`、信任网关 UID/GID、租约 / 超时、额外 Origin）。                                                                                                                                                |
| `src/auth`     | `PeerCred` 读取与失败关闭鉴权中间件：校验 `SO_PEERCRED`、数字 `X-Trim-Userid`、`X-Trim-Username`（严格白名单，拒绝路径穿越）及 `X-Trim-Isadmin`（`true` / `false`）、同源 `Origin` / `Sec-Fetch-Site`，兼容网关改写的 Host / Origin 与 FN Connect 域名。绝不通过放宽 Socket 权限或 root 运行绕过。 |
| `src/gateway`  | Unix Socket 上的 HTTP/1.1 服务（`.with_upgrades()` 保持 WS）；路由前剥离网关前缀（默认 `/app/niuterm`）；托管 `ui/` 静态资源与 SPA fallback；`/ws` 双向桥接与租约 / 超时治理；`/api/health`、`/api/session`、`/api/connections`、`/api/host-keys/forget`。 |
| `src/protocol` | 与前端 `frontend/src/types/protocol.ts` 一一对应的 WS 消息定义、目标校验、限额常量与令牌桶限流。                                                                                                                                                           |
| `src/session`  | `SessionManager` 维护全局 / 每用户会话上限与取消令牌。                                                                                                                                                                                                     |
| `src/store`    | 在应用数据目录 `${TRIM_PKGVAR}/users/${username}/` 下按 fnOS 用户名隔离保存连接元数据、加密凭据与每用户密钥；用户名白名单校验、目录 0700、文件 0600、原子写入、≤30 条、字段白名单；凭据输入只写不读。                                                                                                                                    |
| `src/ssh`      | `russh` 客户端 Handler：TOFU `known_hosts` 与密钥变更拒绝、密码 / 公钥 / 键盘交互认证、私钥解析（OpenSSH / PEM / PPK）、PTY/Shell 通道、窗口变更与保活（15s × 3）。                                                                                        |
| `src/diag`     | 日志初始化与有界诊断事件环；禁止记录按键、密码、私钥、口令与终端输出。                                                                                                                                                                                     |
| `src/main`     | 解析配置、绑定 Unix Socket、设置权限（0600 / 0660）、读取 `SO_PEERCRED`、接受连接、SIGTERM 优雅退出。                                                                                                                                                      |

## 运行时配置

后端 `niuterm` 命令行参数：

| 参数                                   | 默认值         | 说明                                              |
| -------------------------------------- | -------------- | ------------------------------------------------- |
| `--socket-path`                        | `app.sock`     | 与 fnOS 网关共享的 Unix Socket 路径               |
| `--ui-dir`                             | `ui`           | 静态前端目录（安装后为 `${TRIM_APPDEST}/ui`）     |
| `--data-dir`                           | `app/var`      | 持久化数据目录（日志 / PID / `users/{username}`；安装后为 `${TRIM_PKGVAR}`） |
| `--config-dir`                         | `app/etc`      | 保留配置目录（安装后为 `${TRIM_PKGETC}`；兼容旧版全局密钥） |
| `--base-path`                          | `/app/niuterm` | 网关暴露的 URL 前缀；带前缀与不带前缀的请求均可用 |
| `--trusted-gateway-uid`                | `0`            | 受信任网关 UID；真机核实后可调整                  |
| `--trusted-gateway-gid`                | 未设置         | 设置后 Socket 权限为 `0660`，否则 `0600`          |
| `--lease-seconds`                      | `60`           | 登录态租约时长（秒）                              |
| `--idle-timeout-minutes`               | `60`           | 空闲超时（分钟，仅真实终端 I/O 刷新）             |
| `--max-session-hours`                  | `8`            | 会话最大寿命（小时）                              |
| `--allowed-origins`                    | 空             | 额外信任的 Origin（逗号分隔）                     |
| 环境变量 `NIUTERM_ALLOWED_ORIGINS`     | 空             | 同 `--allowed-origins`，两者合并                  |
| 环境变量 `NIUTERM_TRUSTED_GATEWAY_UID` | —              | 由 `cmd/main` 读取并传给 `--trusted-gateway-uid`  |

## HTTP / WebSocket 接口

除 `/api/session` 的额外豁免外，全部路径都经过鉴权中间件。网关前缀在路由前剥离。

| 方法与路径                   | 说明                                                                                                                                                       |
| ---------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `GET /api/health`            | 返回 `ok`                                                                                                                                                  |
| `GET/POST /api/session`      | 颁发 5 分钟有效、一次性、绑定 UID 的 WebSocket token：`{"token":"<hex>"}`；响应 `no-store`、无 CORS                                                        |
| `GET /api/connections`       | 返回当前 fnOS 用户的连接元数据：`{"connections":[...]}`；`no-store`                                                                                        |
| `PUT /api/connections`       | 整体替换连接列表：`{"connections":[...]}`；可附带一次性凭据写入字段，返回净化后的连接列表；`no-store`                                                      |
| `POST /api/host-keys/forget` | 清除单台主机指纹：`{"host":"...","port":22}`，仅删除精确 `host:port` 的 `known_hosts` 记录，返回 `{"target":"host:port","cleared":true/false}`；`no-store` |
| `GET /ws?token=<token>`      | WebSocket 握手；token 由 `/api/session` 换取，校验 UID 一致；握手消息为 `hello`                                                                            |
| 其他非 API / WS 路径         | SPA fallback 到 `ui/index.html`                                                                                                                            |
| `assets/*`                   | 带内容哈希的静态资源长缓存；`index.html` 不缓存                                                                                                            |

### 连接配置对象

```json
{
  "id": "string",
  "name": "显示名称",
  "host": "127.0.0.1",
  "port": 22,
  "username": "root",
  "authMethod": "password",
  "hasPassword": true,
  "hasPrivateKey": false,
  "locked": false,
  "createdAt": 1766764800000,
  "updatedAt": 1766764800000
}
```

`PUT /api/connections` 中可附加只写字段：`password`、`privateKey`、`keyPassphrase`、`clearCredential: true`。这些字段不回传，也不写入 `connections.json`。

### 导入 / 导出格式

`format: "niuterm.connections"`、`version: 1`，每条仅白名单字段 `name`、`host`、`port`、`username`、`locked`。限制：≤64 KiB、≤30 条、仅 JSON、合并去重、不含任何凭据。

## WebSocket 协议

消息类型与 `src/protocol/mod.rs`、`frontend/src/types/protocol.ts` 保持一致。

### 客户端 → 服务端

| `type`          | 字段                                                                                                                                         |
| --------------- | -------------------------------------------------------------------------------------------------------------------------------------------- |
| `hello`         | `host`、`port`、`username`、`cols`、`rows`、`px_w`、`px_h`；可选 `connection_id`、`auth_method`、`password`、`private_key`、`key_passphrase` |
| `input`         | `bytes: number[]`                                                                                                                            |
| `ack`           | `seq: number`                                                                                                                                |
| `resize`        | `cols`、`rows`、`px_w`、`px_h`                                                                                                               |
| `auth_response` | `value: string`                                                                                                                              |
| `renew`         | 无字段，前端在收到保活续期提示后发送                                                                                                         |

### 服务端 → 客户端

| `type`        | 字段                              |
| ------------- | --------------------------------- |
| `ready`       | `session_id: string`              |
| `output`      | `seq: number`、`bytes: number[]`  |
| `auth_prompt` | `prompt: string`、`echo: boolean` |
| `keepalive`   | `renew_hint: boolean`             |
| `close`       | `reason: string`                  |

### 协议与流控限额

| 常量                                | 值                     |
| ----------------------------------- | ---------------------- |
| `MAX_INPUT_FRAME`                   | 16 KiB                 |
| 输入令牌桶                          | 64 KiB/s，突发 128 KiB |
| 输出令牌桶                          | 1 MiB/s，突发 2 MiB    |
| `ACK_WINDOW`                        | 128 KiB                |
| WS 心跳 / 超时 / 写超时             | 20s / 45s / 10s        |
| `MAX_AUTH_RESPONSE_LEN`             | 4 KiB                  |
| `MAX_PRIVATE_KEY_LEN`               | 32 KiB                 |
| `MAX_HOST_LEN` / `MAX_USERNAME_LEN` | 255 / 128              |
| 全局 / 每用户 PTY 上限              | 12 / 6                 |
| 前端标签页上限                      | 6                      |
| 保存连接上限                        | 30                     |
| 导入文件上限                        | 64 KiB                 |
| 连接名称上限                        | 64 字符                |

## 前端结构

- `src/App.vue`：主布局、连接表单、标签页外壳、顶栏、语言 / 主题切换。
- `src/components/ConnectionManager.vue`：连接列表、搜索、排序、重命名、锁定、删除。
- `src/components/TerminalPane.vue`：xterm 终端、WS 连接、尺寸同步、搜索 / 复制 / 粘贴 / 导出 / 清屏、快捷按键栏、认证输入横幅。
- `src/stores/connection.ts`：连接配置状态与服务端 `/api/connections` 同步、导入导出、串行化写操作。
- `src/stores/terminal.ts`：标签页状态、主题持久化。
- `src/i18n/`：`zh-CN`、`zh-TW`、`en` 文案与后端错误本地化。
- `src/utils/`：`api.ts` 请求封装、`config.ts` 导入导出解析、`target.ts` 目标校验、`id.ts` 随机 ID、`protocol.ts` 共享类型。
- `src/styles/main.css`：响应式布局与浅 / 深色主题样式。

前端为纯静态 SPA，产物输出到 `frontend/dist/`，打包时复制到 `niuterm/app/ui/`，由后端通过 Unix Socket 托管，无外部 CDN。

## 持久化文件

个人数据位于应用私有可写数据目录 `${TRIM_PKGVAR}/users/${username}/`，按 fnOS 用户名隔离（目录权限 `0700`，用户名为严格白名单，拒绝空值、`.`、`..`、分隔符与控制字符）。`TRIM_PKGVAR` 归独立应用账户 `niuterm` 私有；服务内部再按用户名拆分目录并由服务端校验与设权，不依赖用户可浏览的 `data-share`：

| 文件               | 位置             | 内容                                                   | 权限       |
| ------------------ | ---------------- | ------------------------------------------------------ | ---------- |
| `connections.json` | `${TRIM_PKGVAR}/users/${username}/` | 该用户的连接元数据（不含密码 / 私钥）                  | 0600       |
| `credentials.json` | `${TRIM_PKGVAR}/users/${username}/` | 加密后的密码 / 私钥 / 口令密文，AAD 绑定 UID 与连接 ID | 0600       |
| `credentials.key`  | `${TRIM_PKGVAR}/users/${username}/` | 每用户独立的随机 32 字节 AES-256-GCM 密钥              | 0600       |
| `known_hosts`      | `${TRIM_PKGVAR}/users/${username}/` | 该用户的 TOFU 主机指纹（`host:port -> SHA256:...`）     | 0600       |
| `niuterm.log`      | `${TRIM_PKGVAR}/` | 服务日志（超过 5 MiB 轮转 `.1`）                       | 由服务写入 |
| `niuterm.pid`      | `${TRIM_PKGVAR}/` | 服务进程 PID                                           | 由服务写入 |

### 旧版数据迁移

用户首次请求时按 `X-Trim-Userid` 懒迁移到 `${TRIM_PKGVAR}/users/${username}/`，每用户 `connections.json` 写入后作为迁移完成标记，重复执行不会覆盖新数据；迁移成功后清理旧版数据：

- 旧版 `${TRIM_PKGVAR}/connections.json`（`users[uid]`）与 `credentials.json`（`users[uid][connectionId]`）按 UID 取出该用户条目；凭据先用旧全局密钥（`${TRIM_PKGETC}/credentials.key`，不存在时兼容 `${TRIM_PKGVAR}/credentials.key`）解密，再用该用户新生成的独立密钥重新加密写入；旧密钥缺失或解密失败时仅迁移连接元数据并记录告警。
- 该 UID 迁移成功后从旧版两个文件的 `users` 中移除；仍有其他 UID 时重写保留其余条目，全部迁移完毕或文件为空时删除旧 `connections.json`、`credentials.json` 与旧全局 `credentials.key`。
- 旧版全局 `${TRIM_PKGVAR}/known_hosts` 仅由管理员用户（`X-Trim-Isadmin: true`）在自身目录尚无 `known_hosts` 时复制导入，导入成功后删除旧文件；非管理员不继承旧全局主机信任。

## 会话治理

- 登录态租约默认 60 秒；后端每 20 秒下发 `keepalive` 提示续期，前端 5 秒重试 `renew`；租约过期即回收会话。
- 空闲超时默认 60 分钟，仅真实终端 I/O 刷新；会话最大寿命默认 8 小时。
- 全局 / 每用户 PTY 上限 12 / 6；连接任务通过取消令牌统一回收。
- SSH 保活 15 秒 × 3 次。

## fnOS 应用包结构

- `niuterm/manifest`：应用元数据（包名、版本、平台、入口 `niuterm.main`、`os_min_version = 1.1.3100` 等）。
- `niuterm/app/ui/`：前端资源与图标；`config` 声明 `gatewayPrefix: /app/niuterm`、`gatewaySocket: app.sock`、`type: iframe`、`allUsers: true`。
- `niuterm/config/resource`：空资源声明（不再申请 `data-share`）。
- `niuterm/config/privilege`：默认 `run-as: package`，用户名 / 组名 `niuterm`。
- `niuterm/cmd/`：`main` 服务控制（`start|stop|status|restart`），安装 / 升级 / 卸载 / 配置生命周期回调。
- `niuterm/wizard/uninstall`：卸载数据保留选项 `wizard_data_action`（`keep` 默认 / `delete`）。
- 安装后：`${TRIM_APPDEST}` 存放二进制、UI 与 `app.sock`；`${TRIM_PKGVAR}` 存放日志、PID 与 `users/${username}/` 下的个人连接配置、凭据、密钥与主机指纹。
