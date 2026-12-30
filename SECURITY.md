# 安全策略

## 报告漏洞

请勿通过公开 Issue 报告安全漏洞。使用 GitHub 的「Report a vulnerability」（Security Advisories）私下提交，包含：

- 受影响版本与运行环境（fnOS 版本、架构）
- 复现步骤与影响范围
- 建议的修复方向（可选）

维护者会在确认后协调修复与披露。

## 安全设计约束

- 生产服务仅监听 `${TRIM_APPDEST}/app.sock`，不开放 TCP 终端端口。
- Socket 默认 `0600`，仅信任网关 UID；通过 `SO_PEERCRED`、数字 `X-Trim-Userid`、白名单校验的 `X-Trim-Username`、`X-Trim-Isadmin: true/false` 与同源 `Origin` 校验身份，失败关闭；所有 fnOS 用户可用，个人数据隔离在应用数据目录 `${TRIM_PKGVAR}/users/{username}/`。
- 服务以独立应用账户 `niuterm` 运行，拒绝 root，不加入 sudo/docker 组。
- 不保存 NAS 密码、不自动开启 SSH、不默认提权；SSH 权限由目标账户控制。
- 首次连接展示主机指纹供确认，已知主机密钥变化时拒绝连接。
- 日志仅记录 UID、随机会话 ID、起止时间与原因，不记录按键、密码或终端输出。
- 不得通过放宽 Socket 权限至 `666/777` 或改用 root 运行来「修复」鉴权问题。
