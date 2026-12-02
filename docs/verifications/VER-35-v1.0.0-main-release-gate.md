---
id: VER-35
type: verification
name: v1.0.0 の main 昇格ゲート（G-M1〜G-M9）検証記録
verifies:
  - SPEC-01
  - SPEC-02
  - SPEC-03
  - SPEC-04
  - REQ-05
  - REQ-06
  - REQ-07
  - REQ-08
  - REQ-09
  - REQ-11
  - REQ-14
---

# VER-35: v1.0.0 の main 昇格ゲート（G-M1〜G-M9）検証記録

記録日: 2026-12-02。ゲートの定義と合格基準は `docs/testing/main-release-gate.md`、前回の記録は [VER-34](VER-34-main-release-gate.md)。この記録は `v1.0.0` 候補の一次証跡の集約で、**`main` へのマージとタグ作成は含まない**。録画、生ログ、端末診断情報も含めない。

## 1. 対象

| 区分 | 内容 |
| --- | --- |
| リリース準備 | PR `#612`（`d0ff0e9a` → `develop` `76ab911ef90c8dd4d217f4282def9e728320a69e`、Trail `#185`）。`develop` の CI 4/4 成功（[run 46795816081](https://github.com/shinma06/android-replay-buffer/actions/runs/46795816081)） |
| `origin/main` との履歴同期 | `origin/main`（`6c845302`）を取り込む PR `#613`（ツリー差分 0、`develop` `d4bb5c75935ab3b2aa1d8083cecbb52acbd64cb4`、Trail `#186`）。`develop` の CI 4/4 成功（[run 46801366302](https://github.com/shinma06/android-replay-buffer/actions/runs/46801366302)） |
| 旧形式設定の移行コード | `LegacyV1SettingsMigrator` を撤去し、Konsist KON-5 の固定集合を `emptySet()` に更新。REQ-07 の旧形式 schema 3 / 4 の読取専用互換は維持 |
| `arb-cli` のアップグレード | `upgrade.rs` で `2.0.0-dev*` → `1.0.0` 以降の更新規則を退役し、逆方向の降格を防止（`525fe0b5`）。書き出し先ディレクトリの遅延作成（`d0ff0e9a`）。いずれも無料の Devin Cloud（`swe-2-1-max`）で監査し、`PASS (0 bugs)` |

3 OS の配布ゲートは [`release-gate.yml` run 46792415816](https://github.com/shinma06/android-replay-buffer/actions/runs/46792415816)（`d0ff0e9a`、`version_label=1.0.0`、全 10 ジョブ成功）。以下「GHA」はこの run を指す。旧版には実際に公開済みの `early`（`2.0.0-dev.6621fe2`）を使った。

## 2. ゲート判定（G-M1〜G-M9）

| ゲート | 判定 | 要点 |
| --- | --- | --- |
| G-M1 法務・ライセンス・表記・追跡性 | 合格 | §3 |
| G-M2 Plugin Verifier・ユニバーサル ZIP | 合格 | §4 |
| G-M3 3 OS の配布 ZIP コールドインストール | 合格 | §5 |
| G-M4 メディア正しさ・REQ-11・焼き込み実画素 | 合格（性能は値つきで記録） | §5 |
| G-M5 Linux 実環境の IDE（素の Ubuntu 22.04） | 条件付き合格（読込・親付きライフサイクル・CLI / MCP は合格。ツールウィンドウなどの GUI 操作は未実施） | §6 |
| G-M6 macOS の IDE とエミュレータ | 条件付き合格（隔離 IDE の読込・ライフサイクルとエミュレータ E2E は合格。IDE の GUI 操作は未実施） | §7 |
| G-M7 Windows 実 GUI | 合格 | §5 |
| G-M8 異種クロス監査・オーナー GO | **保留**（オーナーの GO は未取得） | §9 |
| G-M9 実旧版からのアップグレード・親付きライフサイクル | 合格（3 OS で `2.0.0-dev` → `1.0.0`） | §5 |
| 5 層 PDD | 合格 | §8 |

## 3. G-M1: 法務・ライセンス・表記・追跡性

- `check-licenses.py`: 362 パッケージで GPL / AGPL の違反 0 件。4 ZIP すべてに `LICENSE-MIT`・`LICENSE-APACHE`・`THIRD_PARTY_NOTICES.md` を同梱。
- `package_distribution.py --check-core-version 1.0.0` と `--classify-tag v1.0.0`（`stable`、`--latest`）が合格。
- `ArbBrandingGuardTest` 5/5、`ArchitectureKonsistTest` 8/8（KON-5 は `emptySet()`）、`PddContractTablesTest` 8/8、`PddUiFeedbackContractTest` 7/7 が合格。
- `sara check --strict` が合格（REQ 14 件）。

## 4. G-M2: Plugin Verifier・ユニバーサル ZIP

- GHA の `plugin-verifier`: Android Studio `2026.2.2.8`（`AI-262.10968.63.2622.16730706`）で **Compatible**。互換性エラー 0、欠落依存 0、不正な記述子 0。実験的 API の使用 2 件は既知の `VirtualFilePreCloseCheck`。
- ユニバーサル 3 OS の `arb-ide-plugin-1.0.0.zip`（SHA-256 `93bd2bad9ffe…`）。Windows の Gradle `WindowsNamedPipeClientTest` は skip 0 で合格。

## 5. G-M3 / G-M4 / G-M7 / G-M9: GHA の 3 OS 配布ゲート

3 ジョブ（`gate-linux`・`gate-macos`・`gate-windows`）とも 12 セクションがすべて合格。セクション別のチェック数（ジョブのログの表から転記）:

| セクション | Linux | macOS | Windows |
| --- | ---: | ---: | ---: |
| bundle-integrity | 74 | 72 | 71 |
| launchers | 3 | 5 | 3 |
| parent-bound | 5 | 5 | 5 |
| cold-start-ipc | 15 | 15 | 15 |
| fixtures | 1 | 1 | 1 |
| mcp（10 ツール） | 20 | 20 | 20 |
| legacy-read-only | 15 | 15 | 15 |
| suite-b | 10 | 10 | 10 |
| burn-in | 58 | 58 | 58 |
| upgrade-source（実旧版 ZIP の展開） | 4 | 4 | 4 |
| upgrade（実 `2.0.0-dev` → `1.0.0`） | 52 | 52 | 52 |
| tray | 12 | 13 | 11 |

配布 ZIP: Linux `arb-linux-x86_64.zip`（`f775ab1b2240…`）、macOS `arb-macos-arm64.zip`（`96a1950124f7…`）、Windows `arb-windows-x86_64.zip`（`e980644bface…`）。Player Matrix は 3 OS とも FHD30 の 1 s GOP と 5 s GOP で、`share.mp4`・`share-taps.mp4`・トリム後（焼き込みなし・あり）を含め 17/17。

FHD30 の性能（単位 ms、`trim+burn` のみ秒）。各値は 1 回の実測で、CLI 経由のバックエンド。Studio UI の表示遅延とパーセンタイルは測っていない。

| 環境 | GOP | open | scrub | seek | trim | trim+burn |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Linux | 1s | 7.6 | 0.478 | 38.8 | 314.5 | 9.14 s |
| Linux | 5s | 7.8 | 0.501 | 865.8 | 1617.9 | 9.99 s |
| macOS | 1s | 7.9 | 0.289 | 22.5 | 362.8 | 4.35 s |
| macOS | 5s | 8.9 | 0.374 | 842.3 | 1278.8 | 5.65 s |
| Windows | 1s | 15.7 | 0.920 | 42.4 | 303.1 | 8.71 s |
| Windows | 5s | 18.5 | 0.838 | 1063.2 | 1637.3 | 9.85 s |

Windows の追加確認（G-M7）: Gradle の Named Pipe 所有者 SID の試験が skip 0 で合格。`windows_gui_evidence.py` は **17/17 合格**（`arb-tray.exe` の生存と単一インスタンス、Edge での `share.mp4`・`share-taps.mp4` と `win-playback.mp4`、VLC での `share-taps.mp4`、Media Foundation の `1920x1080`。PNG は目視で確認）。実旧版からの `upgrade` 52 項目も合格し、`arb-tray` は `arbd` の再起動後に自動で再接続した。

## 6. G-M5: 素の Ubuntu 22.04 の Devin Cloud（Linux、実 Android Studio）

Ubuntu 22.04.5 LTS（`glibc 2.35`、Docker なし）で、公開済みの `early` の `arb-linux-x86_64.zip`（SHA-256 `07e73cf2…4c8d`）を検証した。

- `sha256sum -c` は 12/12 が OK。同梱プラグインの `native/linux-x86_64` はバイナリと一致。
- 最大 `GLIBC` は `arbd` が `2.35`、`arb-cli` が `2.34`、`arb-tray` が `2.35`。`GLIBC_2.36` 以降は 0。3 バイナリとも `1.0.0`。
- MCP は 10 ツール（`13,663 B`、標準エラー 0 B）。`arb_capture_start` は `-32602` で拒否。
- 親の `SIGKILL` で `arbd` は 48.9 / 51.6 / 75.1 ms に正常終了。`arb-tray` は D-Bus の `StatusNotifierItem` を登録し、標準入力を閉じると 7 ms で正常終了。残留プロセス 0。
- 実 Android Studio `2026.2.2.8`（`AI-262.10968.63.2622.16730706`）: プラグインを読み込み、`ERROR` 0、ARB の例外 0、`GLIBC_2.43` 0。親付きの `arbd 1.0.0` が自動起動し、`arb-tray` は 0（既定は無効）。JVM への `SIGKILL` から 109 ms で `arbd` が終了し、残留プロセス 0。
- 相違 2 件: 指定の Studio ダウンロード URL が 404 だったため、Google の公式リリース一覧の同ビルドを使った（SHA-256 は公開値と一致）。初期設定のデータ共有ダイアログが起動後の処理を止めるため、「送信しない」を 1 回押した。

## 7. G-M6: macOS arm64（ローカル）

GHA の `release-gate-dist` のコールド成果物を使い、リポジトリの変更は 0。

- `arb-macos-arm64.zip`（`96a1950124f7…`）は `SHA256SUMS.txt` の 13/13 が OK。3 バイナリとも `1.0.0`。`arb-tray` は `UIElement`（Dock に出ない）で、単一インスタンスのロックが働く。
- 隔離した Android Studio `2026.2`: `Loaded custom plugins: Android Replay Buffer (1.0.0)`、`ERROR` 0、親付きの `arbd 1.0.0`、`arb-tray` 0。`SIGTERM` と `SIGKILL` のどちらでも、3 秒後に残留プロセス 0。
- API 37 エミュレータ（Android 17）のライブ E2E（コールドの `1.0.0` `arb-cli`）: MCP 10 ツール（`13,603 B`）、`arb_save_and_inspect`、`arb_export_trim` の `reencode_overlay`（`duration_verified=true`、`ffprobe` で 189 フレーム・8.2618 秒が一致）、停止後の `retained_buffer_end` 保存が合格。終了後の残留プロセス 0。
- 注記: 画面が静止していると `arb_screenshot` の `auto` は `capture_frame_stale` で `screencap` に切り替わる（設計どおり）。プラグインの `--cache-dir` / `--runtime-dir` は利用者の通常のキャッシュ（`~/Library/Caches/arb`）を指し、`ARB_DATA_DIR` では変わらない。この確認ではソケットとロックファイル以外に変更はなかった。

## 8. 5 層 PDD と外部のブラックボックス確認

- `pdd-kani.yml`（[run 46795863735](https://github.com/shinma06/android-replay-buffer/actions/runs/46795863735)、`76ab911`）: 必須 6/6 成功。**Kani 165/165**（K1〜K25）、**Miri 122/122**（9 件 ignored）、Rust の `--locked` 816 テスト、JDK 27 の Gradle 387 テスト。
- 10 ツールの MCP は、Android 17 のライブ環境での、内部実装を見ない外部ブラックボックス試験（Round 7 → 8 → 9）で確認した。Round 9 は不具合 0、AX `8.3 / 10`、機能 `8.5 / 10`。MP4 4 本と PNG 2 枚は `ffprobe` / `file` / SHA-256 が一致。

## 9. 保留と未確認の境界

- **G-M5 / G-M6 の IDE の GUI 操作**（ARB ツールウィンドウ、Running Devices のアクション、GUI でのバンドルの閲覧・トリム・共有 MP4 出力）。本記録の Android Studio の確認はプラグインの読込と親付きライフサイクルまでで、これらの操作の動画証跡は含まない。
- **G-M8**: オーナーの明示的な GO は未取得。`main` 昇格 PR での必須チェック（`test`、`os-parity (macos-latest)`、`os-parity (windows-latest)`、`Entire Gates`）と、他ゲートが同一コミットで緑であることの確認も、昇格 PR で行う。本記録の PR は `codex review --base develop` と `entire trail finding` で扱う。
- 物理 USB 端末（Android 9 / 13 以上の実機パネル・音声、Running Devices の物理ミラーリング）。任意の手順は `docs/testing/work-device-smoke-checklist.md`。
- 署名なし配布の初回起動時の OS 警告（macOS Gatekeeper、Windows SmartScreen）。手順は `docs/testing/first-run-os-permissions.md`。
- 任意の週次ジョブ `kani-extended`（無制限の CBMC）。run 46795863735 では、記録時点で `kani-extended (arb-media)` と `kani-extended (arbd)` が失敗、`kani-extended (arb-core)` は実行中。必須の Kani 165/165 と Miri 122/122 は成功。
- Windows と Linux の GUI は CI と Devin の VM 上の確認で、実機デスクトップではない。macOS の Android Studio は隔離環境で、空のプロジェクトを開いて確認した。
