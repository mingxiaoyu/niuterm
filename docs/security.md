# 安全模型

漏洞报告请遵循 [SECURITY.md](../SECURITY.md)，不要通过公开 Issue 报告安全问题。

## 设计约束

- 服务只监听 `${TRIM_APPDEST}/app.sock`，不开放任何 TCP 端口。
- 以独立低权限账户 `niuterm` 运行，拒绝 root；Socket 权限 `0600`（配置受信任 GID 时 `0660`），不得放宽权限或以 root 绕过鉴权。
- 不保存 NAS 登录密码，不默认提权；目标主机权限完全由 SSH 账户控制。

## 请求鉴权链

所有请求（静态资源、API、WebSocket、续期）统一经失败关闭（fail-closed）中间件，详见 [统一网关接入](gateway.md)：

1. **对端凭证**：`SO_PEERCRED` 校验网关进程 UID（默认仅信任 `0`），可选校验 GID。
2. **身份 Header**：`X-Trim-Userid` 纯数字、`X-Trim-Username` 白名单（拒绝路径穿越）、`X-Trim-Isadmin` 严格 `true`/`false`；多值或缺失即拒绝。
3. **同源校验**：`Origin` 与 `Host` / 允许来源比对；`cross-site` / `same-site` 拒绝；兼容网关改写 Host/Origin。
4. **页面请求标记**：前端带 `X-Niuterm-Page: 1`（跨站触发 CORS 预检被拒）。
5. **一次性 WS Token（唯一入口）**：`/api/session` 签发 5 分钟有效、单次使用、绑定 UID 的 token，经 `/ws?token=` 提交（上限 512）；WebSocket 升级必须携带有效 token，缺失或无效即拒绝（fail-closed），不依赖 `Origin`/`Host` 比对、也不设域名白名单。
6. **额外来源**：`--allowed-origins` / `NIUTERM_ALLOWED_ORIGINS` 添加信任 Origin。

身份 `{uid, username}` 注入请求上下文；用户数据按用户名隔离到 `${TRIM_PKGVAR}/users/${username}/`，token UID 与请求 UID 不一致时拒绝。

## SSH 主机校验

- **TOFU**：首次连接展示指纹，用户输入 `yes` 才信任；**密钥变更拒绝**：与已保存指纹不一致时断开，防中间人。
- 指纹存 `users/${username}/known_hosts`（`host:port -> SHA256:...`）；「清指纹」仅删除精确 `host:port`，下次连接重新 TOFU。

## SSH 认证与凭据

- 支持密码、键盘交互、公钥（OpenSSH / PEM / PPK，含口令私钥）；密码 / 口令不回显、不记录。
- 凭据默认不保存；显式勾选后以 AES-256-GCM 加密落盘（每用户独立密钥，AAD 绑定 UID 与连接 ID，文件 0600、原子写入）；API 只回传 `hasPassword` / `hasPrivateKey` 标记。
- 导入 / 导出不含任何凭据；浏览器不保存连接配置或凭据。
- 禁用保存密码版本不落盘任何凭据，连接时一次性输入。
- 旧版全局数据按 UID 懒迁移并用新密钥重新加密，完成后清理；旧 `known_hosts` 仅管理员继承。

## 会话治理与流控

- 租约 60 秒（20 秒提示续期）；空闲 60 分钟（仅真实 I/O 刷新）；最大寿命 8 小时。
- 全局 / 每用户 PTY 12 / 6；输入 64 KiB/s（突发 128 KiB）、输出 1 MiB/s（突发 2 MiB）；单帧 16 KiB、认证响应 4 KiB、私钥 32 KiB。
- 连接任务经取消令牌统一回收。

## 输入校验与日志

- 目标校验前后端一致：拒绝 `host:port` / `user@host` 混写、空白与控制字符；IPv6 规范化。
- 静态资源拒绝目录穿越；API / WS 前缀不被 SPA fallback 吞掉。
- 日志仅记元数据（UID、会话 ID、时间、关闭原因）；禁止记录按键、终端输入输出、密码、私钥、口令。日志 5 MiB 轮转。

## 卸载与数据清理

`wizard_data_action`：`keep`（默认，重装可恢复）或 `delete`（清空 `${TRIM_PKGVAR}` 与 `${TRIM_PKGETC}` 内容，路径为空 / 根 / 含 `..` 时拒绝执行）。
