# Niuterm 文档

飞牛 fnOS 原生 SSH 终端（Vue 3 + Rust / russh / tokio），当前版本 **v1.3.0**。

[English README](../README.en.md)

![Niuterm 实际界面](images/main.png)

## 文档索引

| 文档                           | 内容                                                              |
| ------------------------------ | ----------------------------------------------------------------- |
| [用户指南](user-guide.md)      | 安装、连接管理、密码 / SSH 密钥认证、终端操作、快捷键、导入导出   |
| [架构设计](architecture.md)    | 端到端链路、模块职责、HTTP / WebSocket 接口、协议消息、数据结构   |
| [安全模型](security.md)        | 网关鉴权、会话租约、主机指纹、凭据加密、限流与超时、数据清理      |
| [统一网关接入](gateway.md)     | fnOS 统一网关：Header、跨站防护、WebSocket 接入规范                |
| [构建与发布](build.md)         | 本地开发、检查脚本、Linux / Windows 打包、版本管理、CI 与发布流程 |
| [贡献指南](../CONTRIBUTING.md) | 开发约定、提交规范、PR 流程                                       |
| [安全策略](../SECURITY.md)     | 漏洞私下报告方式                                                  |
| [变更日志](../CHANGELOG.md)    | 版本历史                                                          |
| [许可证](../LICENSE)           | Apache-2.0                                                        |

## 项目速览

- **纯 Rust SSH 客户端**：基于 `russh`，不依赖系统 `ssh` 二进制。
- **fnOS 网关接入**：只监听 Unix Socket，不开放额外 TCP 端口；服务以独立低权限账户运行。
- **离线静态前端**：Vue 3 + Vite + `@xterm/xterm` + Pinia，打包进 FPK，无外部 CDN。
- **多标签终端**：最多 6 个并行标签；连接配置服务端持久化、按 fnOS 用户隔离。
- **认证方式**：密码、键盘交互、SSH 私钥（OpenSSH / PEM / PPK，支持口令私钥）。
- **凭据可选保存**：显式勾选后以 AES-256-GCM 加密落盘，默认不保存；禁用保存密码的版本不保存任何凭据，点击连接时选择密码或 SSH 密钥并输入一次性凭据。
- **双架构 FPK**：`x86_64-unknown-linux-musl` 与 `aarch64-unknown-linux-musl`。
- **界面多语言**：简体中文、繁體中文、English；浅色 / 深色主题。

## 版本约定

- 版本号由仓库根目录 [`VERSION`](../VERSION) 控制，当前为 `1.3.0`。
- 当前版本 v1.3.0（2026-12-30）在 v1.2.0 基础上支持所有 fnOS 用户使用，连接配置、凭据与主机指纹按用户隔离存储并自动迁移旧版全局数据，界面语言默认跟随 fnOS 系统语言，禁用保存密码的版本不保存任何凭据并支持连接时选择密码或 SSH 密钥，WebSocket 升级仅认 `/api/session` 签发的一次性 token；v1.0.0 已在真机 fnOS 完成端到端验证。
