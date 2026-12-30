# 构建与发布

## 环境要求

- Rust stable（推荐 `rustup` 管理，项目 MSRV 1.89，edition 2024）
- Node.js 20.19+ / 22.12+ 与 npm
- 构建 Linux 静态二进制：Linux 或 WSL、`rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl`、`zig`（作为 musl 交叉 C 编译器）、binutils（`readelf` / `od`）
- 生成 FPK：飞牛官方 `fnpack` 1.3.4（可由 `scripts/download-fnpack.sh` 下载）

Windows 原生构建使用 `scripts-win/build-fpk.ps1`，自动下载 `zig`、`cargo-zigbuild`、Windows 版 `fnpack` 并修复打包权限（仅 x86）。

## 本地开发

```bash
# 前端：构建到 frontend/dist/（打包时复制进 niuterm/app/ui/）
cd frontend
npm ci
npm run build
npm run type-check
cd ..

# 后端：检查与构建
cargo check
cargo test --all-targets
cargo build --release
```

后端依赖 Unix Socket，仅支持 Linux / WSL / fnOS；非 Unix 平台可执行 `cargo check` 但不能运行服务。

前端开发服务器可运行 `npm run dev`，但浏览器直连不到 Unix Socket 后端；完整联调需在 WSL / Linux 中通过构建后的静态资源与真实 fnOS 网关或本地验收脚本进行。

## 代码检查

```bash
./scripts/check.sh
```

或手动执行：

```bash
cargo fmt --all -- --check
npx prettier . --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cd frontend && npm ci && npm run build
```

Prettier 配置为无分号、单引号、120 列、尾随逗号；`package-lock.json`、`frontend/package-lock.json`、`Cargo.lock`、`niuterm/app/ui/`、构建产物被 `.prettierignore` 忽略。

## 打包 FPK

### Linux / WSL

```bash
./scripts/check.sh
ZIG=/path/to/zig ./scripts/build-linux-musl.sh all   # x86 + arm 静态 musl 二进制
FNPACK=/path/to/fnpack ./scripts/build-fpk.sh x86
FNPACK=/path/to/fnpack ./scripts/build-fpk.sh arm
```

说明：

- `scripts/download-fnpack.sh` 可下载官方 fnpack 1.3.4 到 `.tools/fnpack` 并校验 SHA256。
- `scripts/build-linux-musl.sh [x86|arm|all] [--no-password-save]` 使用 `zig cc` 包装器交叉编译并调用 `scripts/check-elf.sh` 校验 ELF 架构与静态链接。传入 `--no-password-save` 或设置 `NIUTERM_DISABLE_PASSWORD_SAVE=1` 时传递 `cargo --no-default-features`，编译不持久化保存凭据的版本；SSH 密码、私钥与口令仍可登录与保存，但仅保存在进程内存中，重启后失效。
- `scripts/build-fpk.sh [x86|arm|all] [--no-password-save]` 构建前端、校验二进制、暂存 `niuterm/`、写入版本与平台、调用 `fnpack`、输出 `dist/Niuterm-<version>-<platform>-password-save.fpk`（禁用保存密码时为 `Niuterm-<version>-<platform>.fpk`）与 `dist/SHA256SUMS`。禁用保存密码的版本需同时以相同模式编译二进制与前端。
- `scripts/sync-version.sh [版本] [manifest] [x86|arm]` 把版本与平台写入 manifest（`build-fpk.sh` 在暂存目录中自动调用）。
- 版本由 `VERSION`（`x.y.z` 或 `x.y.z-r`）控制，可用 `PKG_VERSION` 覆盖。

### Windows

```powershell
powershell -ExecutionPolicy Bypass -File scripts-win\build-fpk.ps1
```

一次构建两个版本的 x86 产物：`dist\Niuterm-<version>-x86-password-save.fpk`（可保存密码）与 `dist\Niuterm-<version>-x86.fpk`（不持久化保存凭据，密码与私钥仅存内存），校验和写入 `dist\SHA256SUMS`。可通过 `PKG_VERSION`、`ZIG`、`CARGO_ZIGBUILD`、`FNPACK`、`FNPACK_KEY` / `FNPACK_CERT` 环境变量覆盖默认值。

### 签名

默认生成未签名调试包（`fnpack build --nosign`）。正式分发时设置 `FNPACK_KEY` 与 `FNPACK_CERT`（Linux 构建脚本也支持 `NIUTERM_SIGN=1` 使用 fnpack 默认签名配置），导入开发者证书后去掉 `--nosign`。

GitHub Actions 可通过仓库 Secrets 自动签名：在 `Settings → Secrets and variables → Actions` 配置 `FNPACK_KEY_B64` 与 `FNPACK_CERT_B64`，值为开发者密钥与证书文件的 Base64 编码（单行）。构建时 workflow 将两者解码到 `$RUNNER_TEMP/developer.key` 与 `$RUNNER_TEMP/developer.crt`（`umask 077`），并通过 `FNPACK_KEY` / `FNPACK_CERT` 传给 `scripts/build-fpk.sh`。两个 Secrets 必须同时配置；未配置或只配置其一时输出 warning 并继续生成未签名调试包。

## 版本管理

当前版本 **1.2.0**，版本号分布在：

- `VERSION`
- `Cargo.toml`、`Cargo.lock`（`niuterm` 包）
- `package.json`、`package-lock.json`
- `frontend/package.json`、`frontend/package-lock.json`
- `niuterm/manifest`（打包时也会由 `scripts/sync-version.sh` 按 `VERSION` 写入暂存包）

升级版本时同步修改以上文件，并更新 `CHANGELOG.md`。CI 的 FPK 构建在 `VERSION` 变更推送或 `v*` 标签时触发。

## 生命周期验收

`tests/accept_lifecycle.sh` 在临时目录模拟 fnOS 解包与安装流程：

```bash
tests/accept_lifecycle.sh dist/Niuterm-1.2.0-x86.fpk x86
```

验证内容：FPK 解包与 `cmd/` 可执行、install / upgrade / uninstall 脚本流程、Socket 权限、HTTP 健康检查、经 Unix Socket 访问静态 `index.html` 与带前缀 API、一次性 token 的 WebSocket 升级、单进程运行、卸载时保留或删除数据。需要 bash 与支持 `--unix-socket` 的 curl。

## CI / CD

- `.github/workflows/ci.yml`：push 到 `main` 与 PR 时执行 Rust format / clippy / test，以及根目录 Prettier 检查、前端 type-check 与 build。
- `.github/workflows/build-fpk.yml`：在 `VERSION` 变更推送、`v*` 标签或手动触发时执行格式检查，并构建 x86 / arm 双架构的标准版与禁用保存密码版（4 个 FPK），上传 `dist/` 为构件的 artifact。禁用保存密码版通过 `NIUTERM_DISABLE_PASSWORD_SAVE=1` 同步作用于前端与后端（`cargo --no-default-features`），文件名不带后缀；可保存密码版带 `-password-save` 后缀。构建环境安装固定版本 zig 0.14.1 并校验 SHA256。若配置了 `FNPACK_KEY_B64` 与 `FNPACK_CERT_B64` Secrets，则自动解码并使用开发者证书签名，否则输出 warning 并生成未签名调试包。
- `.github/dependabot.yml`：每周检查 cargo、npm（`/frontend`）与 GitHub Actions 更新。

## fnOS 生命周期脚本

| 脚本                                    | 行为                                                                                                    |
| --------------------------------------- | ------------------------------------------------------------------------------------------------------- |
| `cmd/main`                              | `start` / `stop` / `status` / `restart`；校验二进制与 `ui/index.html`，启动后等待 Socket 就绪，日志轮转 |
| `cmd/install_init`                      | 安装前停止旧服务                                                                                        |
| `cmd/install_callback`                  | 安装后重启服务加载新文件                                                                                |
| `cmd/upgrade_init` / `upgrade_callback` | 升级前停止旧服务，升级后重启；旧版全局数据由服务在用户首次访问时按 UID 懒迁移到应用数据目录并清理旧文件                    |
| `cmd/uninstall_init`                    | 卸载前停止服务                                                                                          |
| `cmd/uninstall_callback`                | 仅在 `wizard_data_action=delete` 时清空 `${TRIM_PKGVAR}` 与 `${TRIM_PKGETC}` 内容              |
| `cmd/config_init` / `config_callback`   | 应用配置变更占位回调                                                                                    |

所有脚本使用 `TRIM_APPDEST`、`TRIM_PKGVAR`、`TRIM_PKGETC`、`TRIM_TEMP_LOGFILE`、`TRIM_APPNAME` 等标准环境变量；服务日志写入 `${TRIM_PKGVAR}/niuterm.log`，个人连接配置、加密凭据、每用户密钥与主机指纹写入应用数据目录 `${TRIM_PKGVAR}/users/{username}/`。

## 发布检查清单

1. 更新所有版本号文件为 `1.2.0`，补充 `CHANGELOG.md`。
2. 运行 `./scripts/check.sh` 与 `cargo test --all-targets`。
3. 构建 x86 / arm 静态二进制与 FPK，生成并核对 `dist/SHA256SUMS`。
4. 运行 `tests/accept_lifecycle.sh` 验证安装 / 升级 / 卸载与数据保留。
5. 真机 fnOS 验证网关鉴权、SSH 密码与公钥认证端到端流程（v1.0.0 已完成真机验证）。
6. 需要公开分发时使用开发者证书签名后发布，并附带 FPK 与校验和。
