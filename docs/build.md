# 构建与发布

## 环境要求

- Rust stable（MSRV 1.89，edition 2024）、Node.js 20.19+ / 22.12+
- Linux 静态二进制：Linux / WSL、musl targets、`zig`（交叉 C 编译器）、binutils
- FPK：飞牛官方 `fnpack` 1.3.4（`scripts/download-fnpack.sh` 可下载并校验 SHA256）
- Windows 原生构建：`scripts-win/build-fpk.ps1`（自动下载 zig / cargo-zigbuild / fnpack，仅 x86）

## 本地开发与检查

```bash
cd frontend && npm ci && npm run build && npm run type-check && cd ..
cargo check && cargo test --all-targets && cargo build --release
./scripts/check.sh   # fmt + Prettier + clippy -D warnings + test + 前端 build
```

后端依赖 Unix Socket，仅支持 Linux / WSL / fnOS；前端 `npm run dev` 无法直连 Socket 后端，完整联调需在 WSL / Linux 经真实网关或 `tests/accept_lifecycle.sh` 进行。Prettier 配置：无分号、单引号、120 列。

## 打包 FPK

### Linux / WSL

```bash
ZIG=/path/to/zig ./scripts/build-linux-musl.sh all    # x86 + arm 静态二进制
FNPACK=/path/to/fnpack ./scripts/build-fpk.sh x86     # 逐架构打包
FNPACK=/path/to/fnpack ./scripts/build-fpk.sh arm
```

- 脚本支持 `--no-password-save`（或 `NIUTERM_DISABLE_PASSWORD_SAVE=1`）构建禁用保存密码版，需二进制与前端同模式构建。
- 产物：`dist/Niuterm-<version>-<platform>-password-save.fpk`（禁用版无 `-password-save` 后缀）与 `dist/SHA256SUMS`。
- 版本由 `VERSION` 控制（可用 `PKG_VERSION` 覆盖），由 `scripts/sync-version.sh` 写入 manifest。

### Windows

```powershell
powershell -ExecutionPolicy Bypass -File scripts-win\build-fpk.ps1
```

一次产出 x86 两个版本（可保存密码 / 禁用保存）与 `SHA256SUMS`；可用 `PKG_VERSION`、`ZIG`、`FNPACK`、`FNPACK_KEY` / `FNPACK_CERT` 覆盖。

### 签名

默认 `--nosign` 生成调试包。正式分发设置 `FNPACK_KEY` / `FNPACK_CERT`（或 `NIUTERM_SIGN=1`）。GitHub Actions 配置 Secrets `FNPACK_KEY_B64` / `FNPACK_CERT_B64` 自动签名，缺省时出 warning 并继续生成未签名包。

## 版本管理

当前版本 **1.2.0**。发版时同步修改：`VERSION`、`Cargo.toml` / `Cargo.lock`、`package.json` / `package-lock.json`、`frontend/package.json` / `frontend/package-lock.json`、`niuterm/manifest`，并更新 `CHANGELOG.md`。CI 在 `VERSION` 变更推送或 `v*` 标签时构建。

## 生命周期验收

```bash
tests/accept_lifecycle.sh dist/Niuterm-1.2.0-x86.fpk x86
```

验证解包、install / upgrade / uninstall 流程、Socket 权限、HTTP 健康检查、带前缀 API、一次性 token 的 WS 升级、卸载数据保留 / 删除。需 bash 与支持 `--unix-socket` 的 curl。

## CI / CD

- `ci.yml`：push / PR 跑 format、clippy、test、Prettier、前端 type-check 与 build。
- `build-fpk.yml`：`VERSION` 变更、`v*` 标签或手动触发，构建 4 个 FPK（双架构 × 两版本）并上传 artifact；固定 zig 0.14.1。
- `dependabot.yml`：每周更新检查。

## fnOS 生命周期脚本

| 脚本                                    | 行为                                                             |
| --------------------------------------- | ---------------------------------------------------------------- |
| `cmd/main`                              | start / stop / status / restart；校验产物、等待 Socket、日志轮转 |
| `cmd/install_init` / `install_callback` | 安装前停止旧服务，安装后重启                                     |
| `cmd/upgrade_init` / `upgrade_callback` | 升级前停止、升级后重启；旧版数据懒迁移                          |
| `cmd/uninstall_init` / `uninstall_callback` | 卸载前停止；仅 `wizard_data_action=delete` 时清空数据         |
| `cmd/config_init` / `config_callback`   | 配置变更占位回调                                                 |

脚本使用 `TRIM_APPDEST`、`TRIM_PKGVAR`、`TRIM_PKGETC`、`TRIM_TEMP_LOGFILE`、`TRIM_APPNAME`；日志 `${TRIM_PKGVAR}/niuterm.log`，用户数据 `${TRIM_PKGVAR}/users/{username}/`。

## 发布检查清单

1. 同步所有版本号文件与 `CHANGELOG.md`。
2. `./scripts/check.sh` 与 `cargo test --all-targets`。
3. 构建双架构 FPK 并核对 `dist/SHA256SUMS`。
4. `tests/accept_lifecycle.sh` 验证生命周期。
5. 真机 fnOS 验证网关鉴权与 SSH 端到端流程。
6. 开发者证书签名后发布，附 FPK 与校验和。
