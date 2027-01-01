# AGENTS.md

## 版本发布流程（Tag & Push）

版本号唯一来源为仓库根目录 `Cargo.toml` 中的 `[workspace.package] version`（`crates/core/src/engine.rs` 的 `APP_RELEASE` 通过 `env!("CARGO_PKG_VERSION")` 读取，无需手动双改）。

每次发布新版本（例如 `X.Y.Z`）按以下顺序执行：

1. **修改版本号**：更新 `Cargo.toml` 中 `[workspace.package]` 的 `version = "X.Y.Z"`（只允许 `X.Y.Z` 三段纯数字格式，勿带 `v` 前缀或预发布后缀）。
2. **更新锁文件并跑全量测试**：
   ```powershell
   cargo test --workspace
   ```
   确认 `Cargo.lock` 已同步且全部测试通过。
3. **提交版本变更并推送主分支**：
   ```powershell
   git add Cargo.toml Cargo.lock
   git commit -m "chore(release): bump version to vX.Y.Z"
   git push origin master
   ```
4. **打标签并推送到远端**（触发 `.github/workflows/release.yml` 自动构建并发布 GitHub Release）：
   ```powershell
   git tag -a vX.Y.Z -m "vX.Y.Z"
   git push origin vX.Y.Z
   ```
5. **确认 CI 发布结果**：
   - `.github/workflows/release.yml` 会校验 `github.ref_name == v<Cargo.toml version>`，不一致会直接失败。
   - 构建完成后会自动上传 `DouNaiTypeless.exe` 与 `SHA256SUMS.txt` 并生成 Release Notes。
   - 可通过 GitHub Actions 页面或 `gh run list --workflow=release.yml` 检查状态。

### 注意事项

- **不要跳过 `git push origin master` 直接推 tag**，否则 Release 对应的提交不在 `master` 上。
- 若 tag 打错或版本号不一致，先修复并删除错误 tag 后重推：
  ```powershell
  git tag -d vX.Y.Z
  git push origin :refs/tags/vX.Y.Z
  ```
- 客户端自动更新（`crates/update`）只识别 `heerheer/DoubaoVoiceIME` 的正式 Release（跳过 draft/prerelease），且资产名必须保持为 `DouNaiTypeless.exe`。
- `release.yml` 中的 `notify-feishu` job 会在 Release 发布成功后向飞书自定义机器人发送消息卡片；需在 GitHub 仓库 Secrets 中配置：
  - `FEISHU_WEBHOOK_URL`（必填，未配置时会输出 warning 并跳过）
  - `FEISHU_WEBHOOK_SECRET`（可选，开启机器人「签名校验」时填写）
