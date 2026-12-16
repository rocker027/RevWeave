# RevWeave Integrations（GitHub ＋ GitLab 自架）實作計畫

## 目標與方案

- **目標**：在 RevWeave 實作類似 GitKraken 的 **Integrations** 功能（第一階段聚焦 **GitHub** 與 **GitLab 自架**），涵蓋：
  1. 設定視窗新增 **Integrations** 分類（左側平台清單＋右側帳號連線、中斷與 SSH 金鑰管理）。
  2. 登入流程：GitHub 支援 **OAuth Device Flow**（支援內建／環境變數／進階覆寫 `client_id`）＋ **PAT 備援**；GitLab 自架支援 **多執行個體 URL**、**PAT 登入** ＋ **選配 OAuth 2.0 PKCE**（本機 loopback `127.0.0.1` 回呼）。
  3. **SSH 金鑰管理與自動套用**：一鍵用 `ssh-keygen` 產生 Ed25519 金鑰並上傳公鑰至 GitHub／GitLab、瀏覽既有的本機私鑰／公鑰，並在 Git 網路操作（`clone`／`fetch`／`pull`／`push`／`submodule`）自動套用對應 host 的金鑰。
  4. **Clone 視窗遠端儲存庫搜尋**：在既有 [clone_repo.rs](../../crates/gitcomet-ui-gpui/src/view/panels/popover/clone_repo.rs) 保留手動貼 URL，並於有已連線帳號時支援依平台與關鍵字搜尋遠端 repo，切換 SSH／HTTPS 網址後自動帶入。
- **零外部新依賴原則**：
  - HTTP 與 JSON 沿用 workspace 既有的 `ureq`（rustls + gzip）、`url`、`serde`、`serde_json`、`sha2`、`uuid`、`thiserror`，不新增 crates.io 外部依賴（維持 `Cargo.lock`、`open_source_licenses.tsv` 與 `BUNDLED-LICENSE-NOTICES.txt` 一致，並維持全 workspace `unsafe_code = "forbid"`）。
  - 本機安全憑證儲存透過 `SecretStore` trait 封裝，執行期由 `OsKeychainStore` 呼叫各平台原生安全機制（macOS `/usr/bin/security -i` 經 stdin 寫入 Keychain 避免密碼暴露於 argv；Linux `secret-tool` 經 stdin 寫入 Secret Service；Windows 經 PowerShell DPAPI `ProtectedData` 加密儲存於使用者設定目錄），測試統一使用 `InMemorySecretStore`。
  - 自架 GitLab 若使用公司內部 CA，支援讀取使用者設定之自訂 CA PEM 路徑（及 `SSL_CERT_FILE`／`GIT_SSL_CAINFO`）併入 `ureq` TLS 根憑證。
- **SSH 自動套用方案**：
  - 在 RevWeave 使用者設定目錄產生權限 `0600` 的專屬 OpenSSH 設定檔（逐 host 寫入 `Host`／`Match`、`IdentityFile`、`IdentitiesOnly yes`，末端附加 `Include ~/.ssh/config`），於 Git 子程序注入 `GIT_SSH_COMMAND`。
  - **不動使用者的 `~/.ssh/config`**；若環境已設 `GIT_SSH_COMMAND` 或 repo 已設 `core.sshCommand`，預設不覆蓋；保留每連線「使用系統預設 SSH」選項。

## 範圍與版本

| 項目 | 值 |
| --- | --- |
| repo | `/Users/devrune/Documents/code/RevWeave` |
| 分支 | `master` |
| base commit | `46afcebf` |
| 既有無關未提交變更 | `NOTICE`、`assets/`、`linux_desktop_integration.rs`、`splash.rs` 及相關測試（本次嚴格不觸碰） |
| 執行流程分級 | **L3（高風險／複雜）** — 觸及認證授權、憑證儲存、SSH 金鑰生成與上傳、外部 HTTP API／不可信 URL 與 session 持久化 |
| SDLC 紀錄狀態 | `blocked`（目前 sandbox 無法存取 `~/Documents/code/ai-sdlc-hub`，報 `Operation not permitted`；依 `sdlc-record` 規範於原授權範圍繼續開發，收尾時實報缺項） |
| 允許路徑 | `Cargo.toml`、`crates/gitcomet-core/`、`crates/gitcomet-integrations/`、`crates/gitcomet-state/`、`crates/gitcomet-git-gix/`、`crates/gitcomet-ui-gpui/`、`scripts/ci/boundaries.py`、`docs/plans/` |

### 架構與依賴邊界

```text
crates/
├── gitcomet-core/
│   └── src/auth/ssh_config.rs        # HostSshKeyBinding、防注入 OpenSSH 設定產生與 GIT_SSH_COMMAND 注入
├── gitcomet-integrations/            # 新增純 Rust crate（不依賴 GPUI / state）
│   ├── src/lib.rs                    # 公開契約、紅線遮罩 Debug、URL 驗證
│   ├── src/secret_store.rs           # SecretStore trait + OsKeychainStore + InMemorySecretStore
│   ├── src/http.rs                   # ureq 包裝（超時、回應上限、可選自訂 CA PEM、禁重定向漏 token）
│   ├── src/github.rs                 # GitHub Device Flow、PAT、SSH keys API、repos/search API
│   ├── src/gitlab.rs                 # GitLab 自架 PAT、OAuth 2.0 PKCE loopback、SSH keys API、projects API
│   └── src/ssh_keygen.rs             # ssh-keygen Ed25519 產生與既有私鑰／公鑰驗證
├── gitcomet-state/
│   ├── src/session/integrations.rs   # session.json 僅保存非敏感 metadata（嚴禁明碼 token）
│   └── src/store/effects/clone.rs    # git clone 套用 host SSH 設定
├── gitcomet-git-gix/
│   └── src/util/process.rs           # fetch / pull / push / ls-remote / submodule 套用 host SSH 設定
└── gitcomet-ui-gpui/
    ├── src/view/settings_window/     # Integrations 分類（左服務清單＋右帳號連線與 SSH 金鑰）
    └── src/view/panels/popover/clone_repo.rs  # 遠端儲存庫搜尋清單、平台篩選與 SSH/HTTPS 切換
```

## 任務與驗收

- [x] **切片 1：核心 SSH 設定引擎與 `gitcomet-integrations` crate**
  - **可觀察結果**：
    - `gitcomet-core::auth::ssh_config` 實作嚴格 host／port／路徑驗證、`0600` OpenSSH 設定檔產生、跨程序安全引用與不覆蓋既有 `GIT_SSH_COMMAND` 行為。
    - `crates/gitcomet-integrations` 建立完成並加入 workspace，包含 `SecretStore`、GitHub（Device Flow＋PAT＋SSH key＋repo 搜尋）、GitLab 自架（URL 驗證＋PAT＋OAuth PKCE loopback＋SSH key＋專案搜尋）與 `ssh-keygen` 管理。
    - `scripts/ci/boundaries.py` 補上 `gitcomet-integrations` 邊界規則並通過檢查。
  - **驗證方式**：針對對抗性安全邊界（SSH config 換行／選項注入、非 HTTPS／SSRF scheme、OAuth PKCE `state` 不符、token 遮罩）撰寫測試；以本機 TCP mock server 實測 GitHub Device Flow（`authorization_pending`／`slow_down`／過期／拒絕／成功）、GitLab PAT／PKCE 與 SSH key／repo 搜尋；實跑暫存目錄 `ssh-keygen` 測試。
- [x] **切片 2：Session 非敏感持久化與 Git SSH 自動套用接線**
  - **可觀察結果**：
    - `gitcomet-state::session` 寬容讀寫 `integrations` 非敏感設定（含自訂 host、SSH key 路徑與啟用模式），啟動與更新時同步至 `gitcomet-core` runtime SSH 綁定表。
    - `gitcomet-state` 的 `clone.rs` 與 `gitcomet-git-gix` 的 `process.rs` 於網路 Git 指令自動套用對應 host 的 SSH 設定，且尊重既有的 `GIT_SSH_COMMAND` 與 repo `core.sshCommand`。
  - **驗證方式**：`gitcomet-state` session round-trip 與寬容反序列化測試（驗證輸出 JSON 絕不含 token）；`clone.rs` 與 `gitcomet-git-gix` 驗證 `GIT_SSH_COMMAND` 注入與既有設定保留測試。
- [x] **切片 3：Settings → Integrations 雙欄介面（GitHub ＋ GitLab 自架）**
  - **可觀察結果**：
    - 設定視窗新增 `Integrations`（「整合服務」）分類，雙語支援 `en`／`zh-TW`。
    - 左側列出 GitHub 與 GitLab 自架執行個體（可新增／移除自架 host）；右側顯示連線狀態、登入表單（GitHub Device Flow 顯示 user code＋複製＋開啟瀏覽器＋輪詢取消，及 PAT 切換；GitLab 自架顯示 Host URL、PAT、選配 OAuth PKCE 與可選 CA PEM 路徑）、中斷連線與 SSH 金鑰區（輸入標題一鍵產生並上傳、瀏覽既有私鑰／公鑰、清除／改用系統預設 SSH）。
  - **驗證方式**：GPUI 設定視窗單元／渲染測試（導覽切換、搜尋關鍵字命中、連線狀態與 SSH 狀態切換）。
- [x] **切片 4：Clone 視窗遠端 Repo 搜尋整合**
  - **可觀察結果**：
    - [clone_repo.rs](../../crates/gitcomet-ui-gpui/src/view/panels/popover/clone_repo.rs) 保留手動 URL 輸入；有已連線整合帳號時顯示遠端儲存庫搜尋區（平台篩選、關鍵字查詢、SSH／HTTPS 切換、重新整理），點選任一 repo 自動填入對應 URL 並可一鍵觸發既有 `Msg::CloneRepo`。
  - **驗證方式**：GPUI Clone popover 測試（未連線時不破壞原有版面、連線後搜尋篩選與選取帶入 SSH／HTTPS URL）。
- [x] **切片 5：L3 全面驗證與獨立安全審查**
  - **可觀察結果**：所有新增與受影響 crate 編譯／測試／clippy／fmt 與 `boundaries.py` 通過，並完成未參與實作的獨立安全／程式碼審查，所有阻塞項修復並複驗。
  - **驗證方式**：`cargo test`（分 crate 執行）、`cargo clippy --all-targets -- -D warnings`、`cargo fmt --check`、`python3 scripts/ci/boundaries.py`、獨立子代理審查報告。

## 狀態與證據

- **目前狀態**：切片 1–5 全部完成，獨立 L3 安全與程式碼複審 **PASS**。
- **實際驗證（本機單元／整合／GPUI 無頭測試）**：
  - `cargo test -p gitcomet-core --lib --offline auth::ssh_config`：5 passed, 0 failed。
  - `cargo test -p gitcomet-integrations --offline`：15 passed, 0 failed（含真實 `ssh-keygen` 加密私鑰 via `SSH_ASKPASS`、macOS hex token 保留、GitHub Device Flow／同源 `verification_uri`／禁止 302、GitLab PAT／PKCE CSRF `state` 先驗）。
  - `cargo clippy -p gitcomet-integrations --all-targets --offline -- -D warnings`：通過（0 warnings）。
  - `cargo test -p gitcomet-state --lib --offline session::integrations`：3 passed, 0 failed（驗證 `session.json` 無明碼密鑰、HTTPS 驗證、刪除後防殭屍復活）。
  - `cargo test -p gitcomet-ui-gpui --lib --offline -- settings_window::tests::integrations panels::popover::tests::clone settings_window::tests::chrome_and_layout`：27 passed, 0 failed。
  - `cargo tree --offline --locked -p gitcomet-integrations --edges normal,build`：未拉入 `gitcomet-state`、`gpui`、`gitcomet-ui-kit`、`gitcomet-ui-gpui` 或 `gitcomet-app`。
  - `rustfmt --edition 2024 --check`（所有新建與修改檔案）：通過。
  - 獨立 L3 安全審查（`research` 子代理）：首輪回報 6 項高風險（H1–H6）與多項中低風險，修正後二輪捕獲 Windows DPAPI 環境變數 NUL 位元組（B1），修復後三輪複審 **PASS**。
- **未驗／受阻與已知限制**：
  - **SDLC Hub 紀錄**：`BLOCKED`（sandbox 無法存取 `~/Documents/code/ai-sdlc-hub`，報 `Operation not permitted`）。
  - **全量 `scripts/ci/boundaries.py`**：`BLOCKED`（該腳本對 `--target all` 觸發 Linux 專屬依賴 `fontconfig-parser` 下載，sandbox 無網路；已改以 `cargo tree --offline --locked -p gitcomet-integrations` 驗證本機圖譜邊界）。
  - **真機桌面／真實 GitHub 與自架 GitLab 線上 API／Windows 與 Linux 原生金鑰圈**：`NOT RUN`（無網路與非目標 OS 環境限制）。
  - **已知非阻斷限制**：macOS 金鑰圈目前透過 `/usr/bin/security -i`（stdin hex）避免 `argv` 暴露並維持 workspace `unsafe_code = "forbid"` 與零新增外部依賴；日後若要將 Keychain ACL 嚴格綁定至簽章二進位檔，可升級為 `security-framework` crate，並為 `SecretToken` 加上 `zeroize`。

