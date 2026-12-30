# 安全模型

漏洞报告请遵循 [SECURITY.md](../SECURITY.md)，不要通过公开 Issue 报告安全问题。

## 设计约束

- 服务只监听 `${TRIM_APPDEST}/app.sock`，不开放任何 TCP 终端端口。
- 服务以独立低权限账户 `niuterm` 运行，拒绝 root，不加入 sudo / docker 组。
- Socket 默认权限 `0600`；仅当配置受信任 GID 时使用 `0660`。不得通过放宽 Socket 权限（如 `0666`/`0777`）或改用 root 运行来绕过鉴权。
- 不保存 NAS 登录密码，不自动开启目标机 SSH，不默认提权；目标主机权限完全由 SSH 账户控制。

## 请求鉴权链

所有请求（静态资源、API、WebSocket、租约续期）统一经过失败关闭（fail-closed）的鉴权中间件：

1. **对端凭证**：通过 Unix Socket `SO_PEERCRED` 检查网关进程 UID（默认仅信任 UID `0`）；配置 `--trusted-gateway-gid` 时同时校验 GID。
2. **网关身份 Header**：`X-Trim-Userid` 必须为纯数字并解析为 fnOS 用户 ID；`X-Trim-Username` 必须为 `^[A-Za-z0-9._-]{1,64}$` 白名单内且不含 `..`（拒绝空值、`.`、`..`、路径分隔符、控制字符），用于用户目录隔离；`X-Trim-Isadmin` 必须严格为 `true` 或 `false`（所有 fnOS 用户均可访问，不再仅限管理员）。
3. **同源校验**：存在 `Origin` 时校验与 `Host` / 允许来源同源；`Sec-Fetch-Site` 为 `cross-site` / `same-site` 时拒绝。兼容 fnOS 网关剥离端口、改写 `Host`/`Origin` 与 FN Connect / 移动端域名（`fnos.net`、`5ddd.com` 及其子域）。
4. **页面请求标记**：前端 API 请求携带自定义头 `X-Niuterm-Page: 1`；跨站请求会触发 CORS 预检而被拒绝，用于在网关改写 `Host`/`Origin` 时证明同源。
5. **一次性 WebSocket Token**：WebSocket 握手前先调用 `GET/POST /api/session` 获取 5 分钟有效、一次性、绑定当前 fnOS UID 的随机 token，经 `/ws?token=...` 提交。token 接口本身不依赖自定义头或改写后的 `Host`/`Origin`（响应无 CORS、跨站不可读），且仍须通过网关 `SO_PEERCRED` 与 `X-Trim-*` 校验，兼容网关剥离自定义请求头；token 数量上限 512。前端取不到 token 时明确报错，不再发起无 token 的 WebSocket。
6. **额外允许来源**：可通过 `--allowed-origins` 或环境变量 `NIUTERM_ALLOWED_ORIGINS`（逗号分隔）添加反向代理使用的信任 Origin。

身份字段 `AuthenticatedUser { uid, username }` 由中间件注入请求扩展；后续连接配置、凭据与主机指纹按该用户名隔离到应用数据目录 `${TRIM_PKGVAR}/users/${username}/`，会话按 UID 统计，WebSocket token 中的 UID 与当前请求 UID 不一致时拒绝。

## SSH 主机校验

- **TOFU 首次信任**：首次连接展示目标主机指纹，用户输入 `yes` 后才写入 `known_hosts`；其他输入断开连接。
- **密钥变更拒绝**：已保存的主机密钥与服务器当前密钥不一致时拒绝连接，防止中间人攻击。
- 指纹以 `host:port -> SHA256:...` 形式保存在各用户目录 `${TRIM_PKGVAR}/users/${username}/known_hosts`。
- **单主机清除**：已登录用户可在连接列表中对单条连接执行「清指纹」（`POST /api/host-keys/forget`，仅接受 `host` + `port`），只移除对应 `host:port` 记录，不影响其他主机指纹或其他连接配置；清除后下一次连接重新走 TOFU 确认。

## SSH 认证

- 支持密码认证、键盘交互认证、SSH 公钥认证（OpenSSH / PEM / PPK 私钥，含带口令私钥）；RSA 使用服务端协商的签名哈希。
- 未保存凭据时，可在连接表单一次性填写，或在终端认证提示中输入（密码 / 口令不回显、不记录）。
- 凭据默认不保存；只有用户显式勾选保存后才加密落盘。明文仅用于建立 SSH 会话。
- 禁用保存密码的版本（`password-save` feature 关闭）不在磁盘持久化任何凭据：加载时清除已有持久化凭据及密钥文件，SSH 密码、私钥及口令仅保存在服务进程内存中，重启后失效；关闭应用后清除全部内存凭据。

## 凭据存储

- 每用户目录为 `${TRIM_PKGVAR}/users/${username}/`（`0700`）；连接元数据（不含凭据）存于该目录 `connections.json`；凭据密文存于 `credentials.json`；每用户独立主密钥存于 `credentials.key`；文件权限均为 `0600`，原子写入；路径解析拒绝符号链接用户目录。
- 加密算法：AES-256-GCM，随机 32 字节密钥，每次写入随机 12 字节 nonce，AAD 为 `niuterm:v1:<fnOS UID>:<连接 ID>`，按用户与连接隔离。
- 主密钥随机生成，不随 FPK 分发、不写入日志或连接配置文件。
- 凭据输入字段只写不读：API 只返回 `hasPassword` / `hasPrivateKey` 标记，密文与明文均不回传前端，输入框不回显。
- 导入 / 导出与 `connections.json` 白名单不包含任何密码、私钥或口令。
- 浏览器 `localStorage` 不保存连接配置或凭据；旧缓存键在加载时清理，卸载删除数据后不会从浏览器缓存回迁。
- 从旧版全局存储升级时，按 UID 懒迁移到 `${TRIM_PKGVAR}/users/${username}/`：凭据使用用户独立新密钥重新加密，迁移成功后从旧文件移除该 UID，全部迁移完成后删除旧 `connections.json`、`credentials.json` 与旧全局 `credentials.key`；旧全局 `known_hosts` 仅对管理员用户复制导入并在成功后删除，非管理员不继承。旧版与新版数据均位于应用私有目录 `${TRIM_PKGVAR}`，不入共享目录。

## 会话治理与流控

- 登录态租约默认 60 秒，后端每 20 秒下发续期提示，前端 5 秒重试；租约过期即回收会话。
- 空闲超时默认 60 分钟，仅真实终端 I/O 刷新；会话最大寿命默认 8 小时。
- 全局 / 每用户 PTY 上限 12 / 6；前端最多 6 个标签；保存连接最多 30 条。
- 输入 / 输出令牌桶限流：输入 64 KiB/s（突发 128 KiB），输出 1 MiB/s（突发 2 MiB）；单输入帧上限 16 KiB；ACK 窗口 128 KiB。
- 单条认证响应上限 4 KiB，私钥上限 32 KiB，主机名上限 255 字节，用户名上限 128 字节。
- 连接任务通过取消令牌统一回收。

## 输入校验

- 目标校验在前后端一致执行：拒绝 `host:port` 与 `user@host` 混写；IPv6 字面量可带方括号并在后端规范化；拒绝空白与控制字符。
- 连接名、ID、JSON 请求体字段按白名单读取；`PUT /api/connections` 拒绝重复目标、非法目标与超限条目；`POST /api/host-keys/forget` 校验目标后仅删除精确的 `host:port` 指纹。
- 静态资源路径解析拒绝目录穿越，未知路径回退到 `index.html`（API / WS 前缀不会被 SPA fallback 吞掉）。

## 日志与诊断

- 仅记录 UID、随机会话 ID、起止时间、关闭原因与认证拒绝结果等元数据。
- 禁止记录按键、终端输入输出、密码、私钥、口令、凭据密文或主密钥。
- 日志超过 5 MiB 轮转保留一份 `.1` 文件。

## 卸载与数据清理

- `wizard/uninstall` 收集 `wizard_data_action`：`keep`（默认）或 `delete`。
- `cmd/uninstall_callback` 仅在 `delete` 时清空 `${TRIM_PKGVAR}` 与 `${TRIM_PKGETC}` 内容（连接配置、加密凭据、主密钥、`known_hosts`、日志等），不删除系统管理的目录本身；路径为空、根目录或包含 `..` 时拒绝执行。
- `keep` 时全部数据保留，重装后可恢复连接配置、凭据与主机指纹。
