---
id: VER-36
type: verification
name: v1.1.0 の main 昇格ゲート（G-M1〜G-M9）検証記録
verifies:
  - SPEC-01
  - SPEC-02
  - SPEC-03
  - SPEC-04
  - REQ-04
  - REQ-05
  - REQ-06
  - REQ-07
  - REQ-08
  - REQ-09
  - REQ-11
  - REQ-14
---

# VER-36: v1.1.0 の main 昇格ゲート（G-M1〜G-M9）検証記録

記録日: 2026-12-03。ゲートの定義と合格基準は `docs/testing/main-release-gate.md`、前回の記録は [VER-35](VER-35-v1.0.0-main-release-gate.md)。この記録は `v1.1.0` 候補の一次証跡の集約で、**`main` へのマージとタグ作成は含まない**。録画、生ログ、端末診断情報も含めない。

## 1. 対象

| 区分 | 内容 |
| --- | --- |
| 候補コミット | `develop` の `fcaa1f09d0761192f718a253fe32f0f070617e3a`（以下「候補」）。リリース準備 PR `#628`（`879ce9ef` → `develop`、Trail `#201`）のマージコミット。`origin/main`（`b4f095bc`）は `develop` の祖先で、`v1.0.0` 以降は 57 コミット（first-parent マージ PR 13 件、`#616`〜`#628`）。VER-35 のような履歴同期 PR は不要だった |
| リリース準備の内容 | 版を `1.1.0` へ（`core/Cargo.toml` と `Cargo.lock` の 9 クレート、`cargo build --locked` でロックファイルは不変）。`docs/releases/v1.1.0.md` の追加、`plugin.xml` の `<change-notes>` と `build.gradle.kts` の既定版。`arb-os` の時計試験を最大 5 回の試行にした（各試行で 90 ms 以上と睡眠誤検出なしを要求し、5 ms 未満の標本が 1 回以上あれば通る。不変条件は緩めていない）。`pdd-verus.yml` の `timeout-minutes` を 20 から 30 へ。`upgrade.rs` の SemVer 表に 3 行（`1.0.0→1.1.0`、`1.1.0-dev→1.1.0`、`1.1.0→1.2.0-dev`）。別系統のエージェント（`antigravity`）による独立監査は 8 ファイルすべてで 0 件（PASS） |
| 本記録の位置づけ | **`VER-36` は候補 `fcaa1f09` の後に積む docs-only のコミット**。`core/`・`ide-plugin/`・`.github/` のツリー差分は `fcaa1f09` に対して 0（追加は本ファイルのみ）。したがって、以下の `fcaa1f09` に対する実測は、本記録を含むコミットにもそのまま当てはまる |
| 候補での CI | `ci.yml` [run 47047043162](https://github.com/shinma06/android-replay-buffer/actions/runs/47047043162): `test`・`os-parity (macos-latest)`・`os-parity (windows-latest)`・`early` が成功（`release-gate` は push のためスキップ）。`early` は `Android Replay Buffer Early (1.1.0-dev.fcaa1f0)`（5 点）に更新された。`pdd-verus.yml` [run 47047043045](https://github.com/shinma06/android-replay-buffer/actions/runs/47047043045) 成功（§8） |

3 OS の配布ゲートは [`release-gate.yml` run 47047077639](https://github.com/shinma06/android-replay-buffer/actions/runs/47047077639)（`develop` から dispatch、`ref=fcaa1f09…`、`version_label=1.1.0`、`previous_release_tag=v1.0.0`、`allow_missing_previous=false`、全 10 ジョブ成功、再試行・flake 0）。以下「GHA」はこの run を指す。`ci.yml` 経由の `release_gate` は U5 の旧版が `early` に固定されるため使わず、`release-gate.yml` を直接起動して、**実際に公開済みの `v1.0.0`** を旧版にした。プレビュータイトルは `Android Replay Buffer v1.1.0`。

GHA のジョブ（所要時間）: `prepare` 6 s、`plugin-verifier` 8 m 20 s、`build` ubuntu 6 m 33 s / windows 4 m 52 s / macos 5 m 09 s、`build-and-assemble`（`release.yml` 経路）23 s、`gate-linux` 2 m 13 s、`gate-macos` 2 m 30 s、`gate-windows` 8 m 13 s、`gate-summary` 6 s。

## 2. ゲート判定（G-M1〜G-M9）

| ゲート | 判定 | 要点 |
| --- | --- | --- |
| G-M1 法務・ライセンス・表記・追跡性 | 合格 | §3 |
| G-M2 Plugin Verifier・ユニバーサル ZIP | 合格 | §4 |
| G-M3 3 OS の配布 ZIP コールドインストール | 合格 | §5 |
| G-M4 メディア正しさ・REQ-11・焼き込み実画素 | 合格（性能は値つきで記録。FFmpeg 9.1 の `-f null` に留意点 1 件、§7・§9） | §5 |
| G-M5 Linux 実環境の IDE（素の Ubuntu 22.04） | 条件付き合格（読込・親付きライフサイクル・CLI / MCP・U5 は合格。ツールウィンドウは 1 回開いて描画を確認しただけで、対話的なクリック操作と動画は未実施） | §6 |
| G-M6 macOS の IDE とエミュレータ | 条件付き合格（実デスクトップの U5、隔離 IDE の読込・ライフサイクル、API 37 エミュレータ E2E は合格。IDE の GUI 操作は未実施） | §7 |
| G-M7 Windows 実 GUI | 合格 | §5 |
| G-M8 異種クロス監査・オーナー GO | **保留**（オーナーの GO は未取得） | §9 |
| G-M9 実旧版からのアップグレード・親付きライフサイクル | 合格（3 OS で実 `v1.0.0` → `1.1.0`、`same_core=false`） | §5〜§7 |
| Verus-First QA（6 層 × 4 シーム） | 合格 | §8 |

### Verus-First QA の層とシーム

層は A `arb-verified`（Verus の無界証明）、B `arb-core`、C エンジン／OS／IO／DEX、D `arbd`、E UX／AX（IDE・トレイ・CLI・MCP）、F 3 OS 配布。シームは X1（層 A ↔ B/C/D、`RS-7`）、X2（Rust ↔ Kotlin/MCP/プロセス）、X3（実機・実画素・AX 外の E2E）、X4（ソース ↔ 3 OS 成果物、`release-gate.yml`）。定義の正本は `docs/proofs/tcb-axioms.md` §1。

| 層 / シーム | 本記録での証跡 | 判定 |
| --- | --- | --- |
| A `arb-verified` | Verus 495 件検証、ミューテーション 445/445 撃墜（§8） | 合格 |
| B `arb-core` | Kani 115、Miri 114（§8）、`verify.sh` の Rust テスト（§3） | 合格 |
| C エンジン／OS／IO／DEX | Kani（`arb-media` 34・`arb-os` 5・`arb-adb` 2）、Miri（`arb-os` 5・`arb-media` 5）、3 OS の実バイナリ | 合格 |
| D `arbd` | Kani 10、Stateright S1〜S3 の実コード再生、親付きライフサイクルの実測（§5〜§7） | 合格 |
| E UX / AX | MCP 10 ツール（3 OS 実測）、Windows の GUI 17/17、IDE の読込（Linux・macOS）。IDE の対話操作は未実施 | 条件付き |
| F 3 OS 配布 | 804/804、コールド ZIP、U5（§5） | 合格 |
| X1 | `RS-7`（本番ラッパ 15 ファイル、自己試験つき）（§8） | 合格 |
| X2 | 共有 JSON 表、`PddContractTablesTest` / `PddUiFeedbackContractTest`、MCP の実プロセス試験 | 合格 |
| X3 | API 37 エミュレータの E2E（macOS）、Windows の実 GUI。物理 USB は未実施（§9） | 条件付き |
| X4 | GHA の 10 ジョブ、コールドの `release-gate-dist`（Linux・macOS で SHA-256 を再照合） | 合格 |

## 3. G-M1: 法務・ライセンス・表記・追跡性

- `check-licenses.py`: 371 パッケージで GPL / AGPL の違反 0 件（準備 PR の監査での実行）。3 OS ZIP とプラグイン ZIP に `LICENSE-MIT`・`LICENSE-APACHE`・`THIRD_PARTY_NOTICES.md` を同梱し、`bundle-integrity` で全件照合した（§5）。
- `package_distribution.py --check-core-version 1.1.0`（`core/Cargo.toml version matches 1.1.0`）と、`release_manifest.py --self-test`（125 チェック）が合格。プレビューのタイトルは `Android Replay Buffer v1.1.0`、`Full Changelog` は `compare/v1.0.0...v1.1.0`。
- 本記録（`docs/verifications/VER-36-v1.1.0-main-release-gate.md`）は `release_manifest.py` が `docs/verifications/VER-<n>-v<version>-*.md` の命名で自動的に見つけ、Stable の本文へリンクする。
- `./core/scripts/verify.sh`（`fmt`・`clippy -D warnings`・テスト・ライセンス・`RS-1`〜`RS-7`・`pdd-check`・`sara check --strict`・REQ カバレッジの 10 ゲート）が、本記録を加えた状態で通過する。
- 製品表示に旧版ラベル（`v2`）は含まれない。`ArbBrandingGuardTest` は準備 PR のローカル実行で 5/5。

## 4. G-M2: Plugin Verifier・ユニバーサル ZIP

- GHA の `plugin-verifier`（Plugin Verifier `1.411`）: Android Studio `2026.2.2.8`（`AI-262.10968.63.2622.16730706`）で **Compatible**。実験的 API の使用 2 件（VER-35 では既知の `VirtualFilePreCloseCheck` だった。今回は件数のみ確認し、内訳は照合していない）。動的プラグインの判定は「IDE の再起動なしで有効化・無効化できる見込み」。検証対象は `1.1.0-SNAPSHOT` としてビルドされたプラグインで、配布する `1.1.0` の ZIP そのものではない（ビルド手順は同じ）。
- ユニバーサル 3 OS の `arb-ide-plugin-1.1.0.zip`（SHA-256 `999706eabf1e…`）。Windows の Gradle は `388 tests ran, 0 skipped`（`WindowsNamedPipeClientTest` を含む）。

## 5. G-M3 / G-M4 / G-M7 / G-M9: GHA の 3 OS 配布ゲート

3 ジョブ（`gate-linux`・`gate-macos`・`gate-windows`）とも 12 セクションがすべて合格。合計は **804/804**（Linux 269、macOS 270、Windows 265）。セクション別のチェック数（ジョブのログの表から転記）:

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
| upgrade-source（実 `v1.0.0` ZIP の展開） | 4 | 4 | 4 |
| upgrade（実 `v1.0.0` → `1.1.0`） | 52 | 52 | 52 |
| tray | 12 | 13 | 11 |
| **合計** | **269** | **270** | **265** |

配布 ZIP のコールド成果物は `release-gate-dist`（artifact ID `15692380187`）。`SHA256SUMS.txt` の 4 ZIP が OK（Linux・macOS はそれぞれ別の環境で再照合した。§6・§7）:

| ファイル | SHA-256 |
| --- | --- |
| `arb-ide-plugin-1.1.0.zip` | `999706eabf1ece86e6875c9f70d282d744f41a70b80c573851bd63ba659a94b8` |
| `arb-linux-x86_64-1.1.0.zip` | `5f8f7028d2892a004013cbcdf36669f36cd06f6943b43f8fbe13ffeab5f731f6` |
| `arb-macos-arm64-1.1.0.zip` | `9a869eec615d5c56aa5e80f7382afab60e64e4699b9c2efa324562df57c03743` |
| `arb-windows-x86_64-1.1.0.zip` | `fa0c4f3478b31eadd5b52b0bd5de3dbad64fe0d5de7809cdf3269a3bb34c7678` |

公開済みの `early`（`1.1.0-dev.fcaa1f0`）の ZIP はこのコールド成果物とはハッシュが異なる（ビルドが別）。本記録の実測にはコールド成果物だけを使った。

Player Matrix は 3 OS とも FHD30 の 1 s GOP と 5 s GOP で、`share.mp4`・`share-taps.mp4`・トリム後（焼き込みなし・あり）を含め、各 OS で 6 件がすべて 17/17（ジョブのログで 3 OS 合計 30 行の `17/17 | PASS` を確認）。

### U5: 実 `v1.0.0` → `1.1.0` のその場アップグレード

公開済みの Release `v1.0.0` の `arb-<os>-<arch>-1.0.0.zip` を取得し、本物の旧 `arbd` を先に起動してから新ビルドへ置換した。3 OS とも `same_core=false`（旧 `arbd` と新 `arbd` の SHA-256 が異なる）で、置換後も `arb-tray` は生存し（U4）、新 `arbd` へ再接続した。旧版は `v1.1.0` の公開後には Release から削除されるため、公開前にこの経路で実測した。

| OS | 旧 ZIP の SHA-256 | 旧 `arbd`（`1.0.0`） | 新 `arbd`（`1.1.0`） | PID |
| --- | --- | --- | --- | --- |
| Linux | `c8cf5732…` | `219391f815d3…` | `d5ffee6512c4…` | `4887 → 4980` |
| macOS | `06cfb61d…` | `eed9f98882e3…` | `22a7463fc8c1…` | `3557 → 3614` |
| Windows | `257a2cd3…` | `b636c748b3b2…` | `fa8159b9bcfb…` | `4912 → 976` |

### FHD30 の性能

`[47..=647]` の GOP 途中トリム。単位 ms（`trim+burn` は秒）。各値は 1 回の実測で、CLI 経由のバックエンド。Studio UI の表示遅延とパーセンタイルは測っていない。

| 環境 | GOP | open | filmstrip | scrub | seek | trim | trim+burn |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Linux | 1s | 3.4 | 56.0 | 0.295 | 30.9 | 214.6 | 5.43 s |
| Linux | 5s | 7.8 | 21.4 | 0.341 | 577.2 | 1016.5 | 6.13 s |
| macOS | 1s | 9.0 | 55.1 | 0.459 | 23.4 | 422.4 | 3.62 s |
| macOS | 5s | 19.1 | 61.6 | 0.697 | 1000.1 | 926.9 | 4.72 s |
| Windows | 1s | 16.6 | 73.0 | 0.751 | 33.6 | 309.0 | 9.18 s |
| Windows | 5s | 17.7 | 24.9 | 0.805 | 1058.0 | 1659.4 | 10.45 s |

性能バー（open ≤ 1 s、seek ≤ 0.2〜0.5 s、trim ≤ 数秒）に対し、5 s GOP の seek は Linux 577 ms、macOS 1000 ms、Windows 1058 ms で目安を超える。VER-35 の同条件（842〜1063 ms）と同程度で、`docs/testing/main-release-gate.md` に従い FAIL ではなく性能指摘として記録する。

### Windows の追加確認（G-M7）

`windows_gui_evidence.py` は **17/17 合格**: 待機時のスクリーンショット、`arb-tray.exe` の 6 秒間の生存と単一インスタンスのロック、トレイのスクリーンショット、Edge での `share.mp4` と `share-taps.mp4` の再生（映像の平均・分散・差分が非黒）、`win-playback.mp4`（16,626 B）、2 秒と 5 秒の画面フレーム、VLC での `share-taps.mp4` 再生、Media Foundation の `1920x1080`（`duration_s=20`、`position_s=1.12`）。PNG は目視で確認した。Gradle の Named Pipe 試験は skip 0 で合格した（§4）。

### アーティファクト（run 47047077639）

`release-gate-dist` `15692380187`、`release-gate-preview` `15692285480`、`release-Linux` `15692265358`、`release-Windows` `15691926170`、`release-macOS` `15690724625`、`gate-windows-report` `15692041290`、`gate-linux-report` `15691932380`、`gate-macos-report` `15691822554`、`plugin-verifier` `15691511111`、`release-gate-windows` `15691092741`、`gate-fixtures-{macOS,Windows,Linux}` `15690917326` / `15690664752` / `15690468799`。

## 6. G-M5: 素の Ubuntu 22.04（Linux、実 Android Studio）

Devin の Linux ホスト（Ubuntu 22.04.5 LTS、カーネル `6.8.0-1060-aws`、`glibc 2.35`、8 vCPU、31 GiB、`systemd-detect-virt` は `kvm`）で、GHA の `release-gate-dist`（run 47047077639 のコールド成果物）を `gh run download` で取得して検証した。

- `sha256sum -c` は 4 ZIP がすべて OK（Linux ZIP `5f8f7028d289…`、プラグイン ZIP `999706eabf1e…`）。同梱の `SHA256SUMS.txt` は 12 ファイルすべてが OK。同梱プラグインの `native/linux-x86_64/arbd` はバイナリと一致（`d5ffee65…`）。
- 最大 `GLIBC` は `arbd` が `2.35`、`arb-cli` が `2.34`、`arb-tray` が `2.35`。欠落ライブラリ 0。3 バイナリとも `1.1.0`。
- MCP（`arb-cli mcp`、プロトコル `2025-11-25`）: `tools/list` は 10 ツール、`arb_status` は 70 ms で `isError:false`（`ARB daemon 1.1.0`、`build_id` が同梱 `arbd` と一致）、標準エラー 0 B、全体 77 ms。`mcp` は切り離された `arbd` を自動起動するため、`arb-cli daemon stop` で止めた。
- 親付きライフサイクル（`arbd --exit-on-stdin-eof` の親に直接シグナル）: `SIGTERM` で `arbd` は 50.7〜51.1 ms、`SIGKILL` で 50.6〜51.7 ms に終了（終了コード 0）。残留 `arbd` 0、ソケットは削除。ログは毎回 `parent gone (Eof); shutting down`。
- U5（実 `v1.0.0` → `1.1.0`、ホスト上の隔離ディレクトリ）: 旧 `arbd 1.0.0`（PID 12580、`build_id` `219391f8…`）の稼働中に、`1.1.0` の `arb-cli --upgrade-if-needed --json status` が「稼働中の arbd を更新します。」を表示し **356 ms** で置換（PID 13139、`build_id` `d5ffee65…`、旧 PID は消滅）。`daemon stop` 後の残留 0。**フラグなしの `1.1.0` `arb-cli status` は旧 `arbd` を置換せず接続するだけ**で、置換は `--upgrade-if-needed`（同梱ランチャーが付与する）のときだけ起こる。
- 実 Android Studio `2026.2.2.8`（`AI-262.10968.63.2622.16730706`、`xvfb-run`、1920x1080、隔離した config / system / plugins / log）: コールドのプラグイン ZIP を展開し、`Loaded custom plugins: Android Replay Buffer (1.1.0)`。ARB の `ERROR` / `SEVERE` 0、ARB の例外 0、非互換 API の失敗 0。親付きの `arbd 1.1.0` が Studio の `java` の子として起動し（`--exit-on-stdin-eof`、`parent_bound:true`）、Studio の `java` への `SIGKILL` から **219.1 ms** で `arbd` が終了、3 秒後に `arbd`・`arb-tray`・Studio の残留 0、ソケット削除。ARB のツールウィンドウを 1 回開き、Compose / Jewel のレイアウトが描画されることをスクリーンショットで確認した。
- 相違・留意点:
  - 指定された Studio のダウンロード URL が 404 だったため、JetBrains の公式リリース一覧のリンク（`android-studio-rabbit2-linux.tar.gz`、1515 MB、HTTP 200）を使った。SHA-256 `b47fdcc0…8304` は一覧の値と一致。
  - 「Help improve Android Studio」の同意ダイアログが `arbd` の起動を止めるため、「送信しない」を 1 回押した（VER-35 と同じ）。
  - ツールウィンドウの日本語は、このホストに `fonts-noto-cjk` がなく豆腐（空の四角）で描画された。環境のフォントの不足で、製品の不具合とは判断していない。
  - `idea.log` に ARB の `WARN` が 12 件（`ArbToolWindowController - ARB device.list poll failed: 端末との通信に失敗しました。`、ツールウィンドウを開いた後）。ホストに `adb` も端末もないためと推測するが、原因は確認していない。`SEVERE` の 5 行はすべて Studio 自身の Android プラグインの `Unable to get SDK location` で、ARB のフレームはない。
  - ホストに Docker が入っていた（デーモン稼働、コンテナ 0）。検証はすべてコンテナの外のホストで直接行ったので、「Docker なし」の素の環境という VER-35 の条件とは異なる。
  - `ARB_DATA_DIR` だけではソケットが `~/.cache/arb/run` に作られるため、`ARB_RUNTIME_DIR` と `ARB_CACHE_DIR` も設定して隔離した。
- 未実施: ツールウィンドウ内の対話的なクリック操作（バンドルの閲覧・トリム・共有 MP4）と動画、物理 USB 端末・エミュレータ・キャプチャ、実際の通知（D-Bus / `libnotify`）と `arb-tray` の GUI、`early` の ZIP の実行（ハッシュの比較のみ）。

## 7. G-M6: macOS arm64 と API 37 エミュレータ（ローカル実環境）

Mac（Apple M5、macOS 27.3）で、GHA の `release-gate-dist` のコールド成果物だけを使った（ローカルの `cargo build` は使っていない）。リポジトリの変更は 0。`ARB_DATA_DIR` / `ARB_CACHE_DIR` / `ARB_RUNTIME_DIR` は毎回 `/tmp` 配下に隔離し、利用者の実キャッシュ `~/Library/Caches/arb` は変更していない。

- **成果物の完全性**: `SHA256SUMS.txt` の 4 ZIP が OK。`arb-macos-arm64-1.1.0.zip` 同梱の `SHA256SUMS.txt` は **13/13 OK**（同梱の IDE プラグインとの一致を含む）。`arbd`（SHA-256 `22a7463fc8c1…`）・`arb-cli`・`arb-tray` とも `1.1.0`、Mach-O 64-bit arm64。
- **実デスクトップの U5（実 `v1.0.0` → `1.1.0`）**: 公開済みの `arb-macos-arm64-1.0.0.zip`（`06cfb61d…`、GitHub の digest と一致）の `arbd`（PID 21670、`build_id` `eed9f988…`）と `arb-tray`（PID 21701）を起動し、`1.1.0` ランチャー（`start-arb.sh cli status`）が **0.68 s** で置換した（PID 21750、`build_id` `22a7463f…`、旧 `arbd` は残らない）。`1.0.0` のトレイは `arbd が応答を停止しました` → `arbd に再接続しました` と標準エラーに出して新 `arbd` へ自動再接続し、`1.1.0` のトレイ（PID 21837）も既存の `1.1.0` `arbd` に接続した（再置換なし）。後片付け後の残留 0。メニューバーのアイコン表示は目視していない。
- **隔離した Android Studio `2026.2`**（`AI-262.10968.63.2622.17032966`、`/Applications/Android Studio.app`。§6 や GHA の `…16730706` より新しいパッチで、`sinceBuild 262.9437.185` / `untilBuild 262.*` の範囲内）: 空のディレクトリをプロジェクトとして開き（ウィンドウを持つ通常の起動で、真のヘッドレスではない）、2 回の起動とも `Loaded custom plugins: Android Replay Buffer (1.1.0)`、`ERROR` 0、ARB を名指しする行は読込の 1 行のみ。親付きの `arbd 1.1.0`（`--exit-on-stdin-eof`、`parent_bound=true`）が自動起動し、`arb-tray` は 0（既定は無効）。Studio への `SIGTERM` で `arbd` は **439.4 ms**、`SIGKILL` で **60.4 ms** に終了し、どちらも 3 秒後の残留 0、`arbd.sock` は消滅。今回は 3 つの環境変数をすべて隔離したので、プラグインの `arbd` も隔離ディレクトリを使った（VER-35 は実キャッシュを指していた）。
- **API 37 エミュレータのライブ E2E**（AVD `arb_api37_arm64`、`emulator 37.1.11`、Android 17、`emulator-5554`、コールドの `1.1.0`）: `arb-cli capture start --wait-connected` で録画を開始し、MCP は ARB の設計どおり受動のため録画開始は `arb-cli` で行った。

| 項目 | 結果 |
| --- | --- |
| `tools/list` | 10 ツール、応答 13,676 B（VER-35 の `1.0.0` は 13,603 B）、標準エラー 0 B |
| `arb_status` | `capture.active=true`、`connected=true`、`buffer.state=live`、`daemon.version=1.1.0`、`input_capture.injected`: `adbd_command` |
| `arb_save_and_inspect`（20 s） | **397 フレーム**、映像 19,974 ms、**ログ 6,927 行**、`video_shortfall` / `log_shortfall` / `window_shortfall` すべて false、`logcat_completeness=verified_no_overflow`（drop 0）、`discontinuity_count=0`、`warning_codes=[]`。`ffprobe` で h264 864×1920、`nb_read_frames=397` |
| `arb_export_trim`（3〜13 s、`share_mp4`、`burn_taps=true`） | `encoding_mode=reencode_overlay`、`duration_verified=true`、`elst_box_count=0`、`faststart=true`、**タップ 10 件を焼き込み**、**453 フレーム**（`overlay_split_held_frames`: 元 230 フレームの静止区間の保持フレームを分割してタップの重畳を時間軸に載せる設計）、**10.000000 s**（映像・音声とも） |
| 独立検証（出力 MP4） | `ffprobe` で `nb_read_frames=453`、`edts` / `elst` 0。`ffmpeg -err_detect explode` の `-f md5`（映像・音声）で**デコードエラー 0**。コンテナの video `dts` は 453 パケット中 非単調 0。タップ位置の 1 フレームを取り出し、`(x=432, y=1080)` に重畳リングがあることを目視確認 |
| `arb_export_trim`（`full_range`、`burn_taps=false`） | `stream_copy`、397 フレーム、映像 19.974544 s・音声 19.994729 s、`duration_verified=true`、`elst` / `edts` 0 |
| 録画停止後 | `buffer_state=retained_after_stop`、`buffered_secs=104`、`can_save=true`。`arb_save`（15 s）は `window_anchor=retained_buffer_end`、**73 フレーム・15.000022 s**、ログ 538 行、`warning_codes=[]`、`-err_detect explode` の md5 エラー 0 |
| 他のツールの煙試験 | `arb_list_bundles`・`arb_timeline_overview`・`arb_query_logs`・`arb_export_frame_png`・`arb_screenshot`（`screencap`、1080×2400）・`arb_inspect_frames`（`contact_sheet`）が成功。必須の `mode` を省いた `arb_inspect_frames` と `arb_capture_start` は `-32602`（後者は設計どおり MCP では利用不可） |

  終了処理は `arb-cli daemon stop`、`adb emu kill`（2.1 s）で、残留 0。

- **留意点（不合格ではない）**:
  1. `ffmpeg 9.1` の `-v error -i <mp4> -f null -` の逐語実行では、保存直後の `video.mp4`・`stream_copy` の MP4・`reencode_overlay` の MP4 のいずれも `Application provided invalid, non monotonically increasing dts to muxer in stream 0` の警告が出る（`null` マルチプレクサ側の警告で、デコーダのエラーではない）。`-c copy -f null`、`-f md5`（`-err_detect explode`）、コンテナの `dts` 検査、`ffprobe -count_frames` ではいずれも 0。原因の切り分けと、`1.0.0` での同条件の比較はしていない（VER-35 は `ffprobe` のフレーム数・長さのみ記録しており、`-f null` は記録していない）。
  2. `reencode_overlay` の出力フレーム数（453）は元のフレーム数（230）と一致しない。`ffprobe` の数は `exported_frame_count` と一致する。VER-35 の「189 フレーム一致」とは意味が異なる。
  3. `arb-cli daemon stop` の直後、接続中の `arb-tray --auto-start` が約 2 秒で `arbd` を再起動した。トレイの `--auto-start` の仕様どおりと解釈し、トレイを止めてから再度 `daemon stop` で終了した。`1.0.0` での差分は確認していない。
  4. Studio は `~/Library/Application Support/Google/discovery/<pid>-ide-instance.json` を隔離の外に書く。`SIGKILL` で残った自分の分だけを削除した。ほかに利用者の実設定・実キャッシュの変更はない。
- **未実施**: Studio のウィンドウの目視（`screencapture` が全面黒で画面を取得できなかった）、ARB ツールウィンドウ・Running Devices のアクション・バンドルの閲覧とトリム・共有 MP4 の GUI 操作と動画、QuickTime / Chrome での目視再生、`arb-tray` を有効にした Studio での親付き終了、Gradle プロジェクトを開いた場合、`arb-tray` のメニュー操作、物理 USB 端末。

## 8. 形式検証・Verus-First QA の実績

本節の数は、候補 `fcaa1f09` か、その直前の `1a6c3624`（`develop` の 1 つ前のマージ）で取得した。両者の差は準備 PR #628 の 8 ファイルで、`arb-verified` を含まない。

- **Verus**（`pdd-verus.yml` [run 47047043045](https://github.com/shinma06/android-replay-buffer/actions/runs/47047043045)、`fcaa1f09`、8 m 47 s、新しい `timeout-minutes: 30` の内）: 12 モジュール（`arb-verified/src` は `lib.rs` を含め 13 ファイル）、意図定義 `INTENT-001〜010`。`[1/5]` マニフェスト同期 OK（`vstd ==0.0.0-2026-11-29-0413`）、`[2/5]` 静的な反則検査 OK（13 ファイル、違反 0）、`[3/5]` **495 件を検証、エラー 0**、`[4/5]` ミューテーションの非空虚性 **445/445 撃墜**（468.8 s）、`[5/5]` レシート出力。
- **Z3 のシード掃引**: `arb-verified` の最終変更コミット `26891836`（PR `#627`、Wave 4-C）で、`smt.random_seed` `1..=40` を既定と `--rlimit 2` で各 40 回（計 **80/80 実行**）ローカルで掃引し、**495 件検証・エラー 0**（資源上限のみの撃墜 0）を確認した記録がコミットメッセージに残っている。`26891836` から候補 `fcaa1f09` の間に `arb-verified` のソース変更はないが、これは CI ではなく PR 作業時のローカル実行であり、`fcaa1f09` での再掃引は行っていない。CI の正本は `pdd-verus.yml` の 495 件。
- **Kani**（必須 **166 本**、拡張集合は廃止、AVCC 走査も必須。`docs/proofs/tcb-axioms.md` の内訳 `arb-core` 115・`arb-media` 34・`arbd` 10・`arb-os` 5・`arb-adb` 2）: `pdd-kani.yml` を 2 回実行した。
  - `1a6c3624`: [run 47040020772](https://github.com/shinma06/android-replay-buffer/actions/runs/47040020772)（push）、必須 6/6 成功。`arb-os` 5/5、`arb-core` 115/115、`arb-adb` 2/2、`arb-media` 34/34、`arbd` 10/10（計 **166/166**）、Miri は `arb-os` 5（7 件 ignored）・`arb-core` 114・`arb-media` mp4 5（2 件 ignored）の計 **124 件が成功**（9 件 ignored）。
  - `fcaa1f09`（候補と同一コミット）: [run 47049747733](https://github.com/shinma06/android-replay-buffer/actions/runs/47049747733)（`workflow_dispatch`）、必須 6/6 成功（`miri` と `kani` 5 ジョブ）。`arb-os` 5/5、`arb-core` 115/115、`arb-adb` 2/2、`arb-media` 34/34、`arbd` 10/10（計 **166/166**、失敗 0）。Miri も同じ件数（124 件成功、9 件 ignored）。最長の `arb-core` は 15 m 56 s、`arb-media` は 15 m 46 s。
- **Miri**: 上記のとおり 124 件が成功（VER-35 は 122 件）。ignored は 9 件で VER-35 と同数。
- **`RS-7`**（S2C 接合の構造ガード）: 本番の委譲ラッパ 15 ファイルを監視し、ラッパが証明済みの核を呼び続けること、判定ロジックを別の表記で再実装しないことを毎コミットで検査する。実ラッパの委譲を壊す自己試験（`check-architecture.py --self-test`）つき。`check-architecture: OK (RS-1..RS-7; 45 RPC methods in parity)`。
- **Stateright S1〜S3**: 共有トレースを本番コードでそのまま再生して検証する（事後録画の期限を永続受付後から数える修正を含む）。
- **Rust ↔ Kotlin の契約**: 共有 JSON 表（`docs/specs/*-table.json`）を Rust の `pdd_contract_tables` と Kotlin の `PddContractTablesTest` / `PddUiFeedbackContractTest` が同時に検査する。
- **準備 PR #628 の独立監査**: `antigravity` が 8 ファイルを精査して 0 件（PASS）。`cargo build --locked`、`check-licenses.py`（371 パッケージ、違反 0）、`release_manifest.py --self-test`（125 チェック）、新しい `upgrade.rs` の 3 行、時計試験を再確認した。

## 9. 保留と未確認の境界

- **G-M8**: オーナーの明示的な GO は未取得。`main` 昇格 PR での必須チェック（`test`、`os-parity (macos-latest)`、`os-parity (windows-latest)`、`Entire Gates`）と、他ゲートが同一コミットで緑であることの確認も、昇格 PR で行う。GitHub のルールセットは、本記録の作成時点で `develop-pr-required` が必須チェックに `test`・`os-parity (macos-latest)`・`os-parity (windows-latest)` の 3 つを、`main-pr-required` は `test` だけを要求している（どちらもレビュー承認 0 件、スレッド解決必須、strict）。`main` の必須チェックが `develop` より少ない点は、ゲートの定義（`os-parity` 2 つと `Entire Gates` も必須）との差分として未解消で、昇格 PR では 4 つ全部が緑であることを個別に確認する。本記録の PR は `codex review --base develop` と `entire trail finding` で扱う。
- **G-M5 / G-M6 の IDE の GUI 操作**（ARB ツールウィンドウでの対話操作、Running Devices のアクション、GUI でのバンドルの閲覧・トリム・共有 MP4 出力）と**動画証跡**。Linux ではツールウィンドウを 1 回開いて描画を確認しただけ（日本語は豆腐）、macOS では画面を取得できなかった。本記録の IDE の確認はプラグインの読込と親付きライフサイクルまでで、対話的なクリックの証跡は含まない。
- **物理 USB 端末**（Android 9 / 13 以上の実機パネル・音声、Running Devices の物理ミラーリング）。録画・音声はエミュレータ（API 37）での確認にとどまる。任意の手順は `docs/testing/work-device-smoke-checklist.md`。
- **署名なし配布の初回起動時の OS 警告**（macOS Gatekeeper、Windows SmartScreen）。手順は `docs/testing/first-run-os-permissions.md`。
- **FFmpeg 9.1 の `-f null` の警告**（§7 の留意点 1）。デコードエラーではないと判断したが、根本原因の切り分けと `1.0.0` との比較は未実施。
- **`main-pr-required` ルールセットの差分**: 必須チェックが `test` だけで、ゲートの定義より少ない（§9 の G-M8）。
- **Z3 のシード掃引**（80/80、495 件）は `arb-verified` 最終変更コミット `26891836` でのローカル実行であり、CI ジョブや候補 `fcaa1f09` での再掃引ではない（§8）。
- **プラグインの Plugin Verifier** は `1.1.0-SNAPSHOT` のビルドに対する結果（§4）。
- **QuickTime / Chrome での macOS の目視再生**、Linux の `arb-tray` の GUI と実通知、Windows 以外の `arb-tray` メニュー操作は未実施。
- Windows と Linux の GUI は CI と Devin の VM 上の確認で、実機デスクトップではない。macOS の Android Studio は隔離環境で、空のプロジェクトを開いて確認した。Linux の U5 と Studio の確認は Docker が入ったホスト上だった（§6）。
- 3 OS の U5 の旧版は公開済みの `v1.0.0` だが、Linux・Windows の実デスクトップでの `arb-tray` を含む U5 は GHA の自動検証のみ（macOS は実デスクトップでも実測した）。
