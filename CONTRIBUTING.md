# 贡献指南

感谢参与 Niuterm。提交前请阅读以下内容。

## 开发流程

1. Fork 仓库并创建特性分支：`git checkout -b feat/<name>`。
2. 保持改动聚焦，遵循现有模块划分（`src/auth`、`src/gateway`、`src/protocol`、`src/session`、`src/store`、`src/ssh`、`src/diag`）。
3. 提交前运行检查和格式化（格式化命令需先安装根目录依赖 `npm ci`）：
   ```bash
   cargo fmt --all
   npx prettier . --write
   cargo fmt --all -- --check
   npx prettier . --check
   cargo clippy --all-targets -- -D warnings
   cargo test
   cd frontend && npm ci && npm run build && npm run type-check
   ```
4. 提交信息采用 Conventional Commits（如 `feat(ssh): add host key verification`）。
5. 发起 Pull Request，说明动机、改动范围与验证结果。

## 安全相关改动

涉及鉴权、Unix Socket 权限、SSH 认证、会话隔离的改动需要格外谨慎：

- 保持失败关闭（fail-closed），不得为绕过鉴权而放宽 Socket 权限（666/777）或以 root 运行。
- 不记录按键、密码、私钥或终端输出。
- 请先按 [SECURITY.md](SECURITY.md) 私下报告漏洞，不要公开提交 PoC。

## 许可与来源

- 贡献代码默认以本项目 [Apache-2.0](LICENSE) 许可发布。
- 请勿向仓库引入来源不明或许可不兼容的代码、图标、字体与样式资源；引入新依赖时同步更新 [NOTICE](NOTICE)。
