---
id: VER-37
type: verification
name: v1.2.0 の main 昇格ゲート（G-M1〜G-M9）検証記録
verifies:
  - SPEC-01
  - SPEC-02
  - SPEC-03
  - SPEC-04
  - SPEC-05
  - SPEC-06
  - REQ-04
  - REQ-05
  - REQ-06
  - REQ-07
  - REQ-08
  - REQ-09
  - REQ-11
  - REQ-14
---

# VER-37: v1.2.0 の main 昇格ゲート（G-M1〜G-M9）検証記録

記録日: 2026-12-04。ゲートの定義と合格基準は `docs/testing/main-release-gate.md`、前回の記録は [VER-36](VER-36-v1.1.0-main-release-gate.md)。この記録は `v1.2.0` 候補の一次証跡の集約で、**`main` へのマージとタグ作成は含まない**。録画、生ログ、端末診断情報も含めない。

## 1. 最終候補と再検証

最終候補は `develop` の [`9f295fb70d0719a9a37be2ef78c17ea700b4ec7b`](https://github.com/shinma06/android-replay-buffer/commit/9f295fb70d0719a9a37be2ef78c17ea700b4ec7b)。昇格監査で、常駐トレイがあると明示的な再起動が終了コード 0 を返しても `arbd` が停止したままになる L-1 の不具合が見つかった。[PR #639](https://github.com/shinma06/android-replay-buffer/pull/639)（[Trail #212](https://entire.com/gh/shinma06/-/trails/212)、修正 `885454af3855273cd3b1333226b8584a9727cc9f`）で、2 個目のトレイが明示起動を受けたときに停止記録を消し、デーモンの応答を待つよう修正した。

初回候補 `f9080679` 以降の製品コード・テストの変更は `core/crates/arb-tray/src/main.rs` と `core/crates/arb-tray/tests/daemon_stop_stays_stopped.rs` の 2 ファイル。文書の差分は [PR #637](https://github.com/shinma06/android-replay-buffer/pull/637) のリリースノートと本記録で、全体では 4 ファイル。[候補間の差分](https://github.com/shinma06/android-replay-buffer/compare/f9080679dc9be3d3f911cff4b34cc2912c86d4e3...9f295fb70d0719a9a37be2ef78c17ea700b4ec7b)

### 同一コミットのクラウドゲート

| Workflow | 起動契機 | 成功ジョブ | 観測結果 | 実行記録 |
| --- | --- | ---: | --- | --- |
| `release-gate.yml` | workflow_dispatch | 10/10 | 3 OS の配布版と実旧版 U5 | [試行 2](https://github.com/shinma06/android-replay-buffer/actions/runs/47302224971) |
| `pdd-kani.yml` | workflow_dispatch | 6/6 | Kani 166 本、Miri 127 件成功 | [試行 1](https://github.com/shinma06/android-replay-buffer/actions/runs/47302224931) |
| `pdd-verus.yml` | workflow_dispatch | 9/9 | 8 レーンで 544 件を証明、ミュータント 470/470 件を検出 | [試行 1](https://github.com/shinma06/android-replay-buffer/actions/runs/47302224721) |
| `ci.yml` | push | 4/4 | test、macOS / Windows、early | [試行 1](https://github.com/shinma06/android-replay-buffer/actions/runs/47302216779) |

成功は計 **29/29**。配布ゲートは `ref=9f295fb70d0719a9a37be2ef78c17ea700b4ec7b`、`version_label=1.2.0`、`previous_release_tag=v1.1.0`、`allow_missing_previous=false` で直接起動した。push CI の任意ジョブ `release-gate` は定義どおりスキップされ、上表の対象は CI の実行対象 4 件。

配布ゲートの[試行 1 の Windows GUI](https://github.com/shinma06/android-replay-buffer/actions/runs/47302224971/job/144941621436) は 16/17。VLC 起動後の `share-taps.mp4` の画面と待機画面の差が表示値 0.0（必要値 4.0）で、ゲートは 8/10 となった。同じ動画は Edge と Media Foundation（1920×1080、再生位置 1.05 秒）で再生できた。待機画面が写った理由としてコールドランナーでの VLC 起動・前面化のタイミングが考えられる［仮説］。同じコミット・同じ配布 ZIP で失敗した Windows ジョブと集約ジョブだけを 1 回再実行し、[試行 2](https://github.com/shinma06/android-replay-buffer/actions/runs/47302224971/attempts/2) では VLC と待機画面の差が 88.8 となり、Windows GUI 17/17、配布ゲート全体 10/10 を確認した。

### 3 OS のコールド ZIP と U5

| OS | 配布検査 | U5 upgrade セクション | 実旧版から置換した arbd の PID |
| --- | ---: | ---: | --- |
| Linux | 269/269 | 52/52 | `4693 → 4767` |
| macOS | 270/270 | 52/52 | `2791 → 2841` |
| Windows | 265/265 | 52/52 | `6636 → 1252` |

合計 **804/804**。各 OS で公開済み `v1.1.0` の ZIP を展開してアップグレードした。`same_core=false` で、すべての旧新バイナリの SHA-256 が異なる。Windows の Gradle は 402 件、skip 0、GUI は **17/17**。Plugin Verifier の結果は `Plugin io.github.shinma06.android-replay-buffer:1.2.0-SNAPSHOT against AI-262.10968.63.2622.16730706: Compatible. 2 usages of experimental API`。配布プラグインの版は `1.2.0`。

[配布成果物 release-gate-dist](https://github.com/shinma06/android-replay-buffer/actions/runs/47302224971/artifacts/15824564169) は 5 ファイル。ダウンロード後、`SHA256SUMS.txt` の 4/4 と macOS arm64 ZIP 内の 13/13 が一致した。

| 配布ファイル | SHA-256 |
| --- | --- |
| `arb-ide-plugin-1.2.0.zip` | `0a4fd58349a38103684aebf195a2fa970ea2eec21414711af2bd1902e96e63d4` |
| `arb-linux-x86_64-1.2.0.zip` | `8adeddcd8da528b28ffced7df58dd9bd3c80bb42483983441538d2062de08fba` |
| `arb-macos-arm64-1.2.0.zip` | `e615e56e55190f702dee0a54d2c11a056de5d9984794d96f29744eaa54c2b3c8` |
| `arb-windows-x86_64-1.2.0.zip` | `14b546d1ea784bdfc6837954b493769a88524147787ae0ea7a46f679ef769a82` |

### FHD30 の実測値

展開した CLI で `[47..=647]` の GOP 途中トリムを各条件 1 回測定した。単位はすべて ms。5 s GOP の seek は Linux 432 ms、macOS 613 ms、Windows 865 ms。macOS と Windows は目安の上限 500 ms を超えた。G-M4 の定義に従い、性能上の指摘として記録する（初回値は §5）。

| OS | GOP | open | filmstrip | scrub | seek | trim | trim+burn |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Linux | 1s | 7.4 | 69.47 | 0.333 | 24.124 | 214.2 | 5728.0 |
| Linux | 5s | 7.6 | 19.398 | 0.348 | 431.898 | 1016.2 | 6828.7 |
| macOS | 1s | 6.9 | 51.2 | 0.223 | 19.969 | 190.0 | 3150.4 |
| macOS | 5s | 7.4 | 19.247 | 0.207 | 613.162 | 815.0 | 3645.4 |
| Windows | 1s | 12.3 | 71.887 | 0.575 | 28.731 | 255.4 | 7813.0 |
| Windows | 5s | 13.3 | 27.06 | 0.706 | 864.608 | 1429.5 | 9136.4 |

### macOS の配布 ZIP で再現した L-1

同梱バイナリだけを使い、隔離した runtime で `arb-tray --headless --auto-start --poll-interval-ms 100` を常駐させた。最初の `system.hello` は `1.2.0`、デーモン PID は `98273`。各操作の直前に `arb-cli daemon stop` を実行し、2 秒間、停止記録が残り `arbd` が応答しないことを繰り返し確認した。

| 2 回目の起動 | 終了コード | 起動後の停止記録 | 起動後の system.hello |
| --- | ---: | --- | --- |
| `arb-tray --auto-start` | 0 | 解除 | `1.2.0`、PID `98279` |
| `start-arb.sh tray` | 0 | 解除 | `1.2.0`、PID `98292` |
| `arb-tray` | 0 | 維持 | さらに 2 秒観測しても停止を維持 |

各操作後のトレイはすべて元の PID `98272` の 1 個。終了後の配布バイナリに対する `pgrep` では `arb-tray`・`arbd` とも残留 0 件。

### IDE・エミュレータの証跡と承認範囲

Ubuntu Android Studio（§6）と macOS Android Studio / API 37 エミュレータ（§7）は初回候補の実測を引き継ぐ。最終候補では変更された L-1 を上記の macOS 配布 ZIP と 3 OS の配布ゲートで再検証した。Item #35 `e851`（2026-12-04 16:27 JST）は、物理 USB、Linux・macOS IDE の手動 GUI 操作と動画、macOS QuickTime / Chrome の手動再生を未実施とする範囲、および A-1 の保存窓先頭原点で最大 0.5533 tick と焼き込み版の `iTunSMPB` 通知を承認した。`e858`（同日 17:09 JST）で、L-1 の修正と再検証を条件に `v1.2.0` 公開と次期 `1.3.0-dev` への同期を承認した。

### 初回候補の記録

以下の初回候補の表と §3〜§9 の数値・成果物 ID は `f9080679` の検証時点のもの。最終候補のジョブ、SHA-256、性能値、常駐トレイの再起動結果は上の表に記録した。

| 区分 | 内容 |
| --- | --- |
| 候補コミット | `develop` の `f9080679dc9be3d3f911cff4b34cc2912c86d4e3`（以下、初回検証の「候補」）。リリース準備 PR [#636](https://github.com/shinma06/android-replay-buffer/pull/636)（Trail `#209`）のマージコミット。`origin/main` は注釈付きタグ `v1.1.0`（`63c532ad079e2dfe5f5a6a0756e5c246f0a0b8f6`）で、`v1.1.0` 以降は 35 コミット。うち 31 コミットが準備 PR 前（`480cf326`）まで、残る 4 コミットが準備 PR #636（最終 HEAD `41fa67b2`）とそのマージ |
| リリース準備の内容 | 版を `1.2.0` へ（`core/Cargo.toml` と `Cargo.lock` の 9 クレート）。`docs/releases/v1.2.0.md` の追加、`plugin.xml` の `<change-notes>` と `build.gradle.kts` の既定版。`upgrade.rs` の SemVer 表に minor の 4 行（`1.1.0→1.2.0`、`1.2.0→1.1.0`、`1.2.0-dev→1.2.0`、`1.2.0→1.3.0-dev`）。準備 PR の独立監査は low の指摘 3 件（半 tick の上限を PTS が連続増加する区間に限定、IDE 管理中の停止後の再起動と同じビルドの再利用の更新条件、pin 圧迫の正の保持上限と CLI の `status` フィールド）で、いずれも文書の明記で解決済み。未解決のレビュースレッドは 0 |
| 本記録の位置づけ | **初回の `VER-37`（PR #637）は `f9080679` の後の docs-only の変更**。`core/`・`ide-plugin/`・`.github/` のツリー差分は `f9080679` に対して 0（文書の変更は本記録とリリースノートの A-1 の説明）。したがって、以下の `f9080679` に対する実測は、PR #637 のマージ時点にも当てはまる |
| 候補での CI | `ci.yml` [run 47249531035](https://github.com/shinma06/android-replay-buffer/actions/runs/47249531035)（push、試行 1）: `test`・`os-parity (macos-latest)`・`os-parity (windows-latest)`・`early` が成功（4/4、`release-gate` は push のためスキップ）。`early` は `Android Replay Buffer Early (1.2.0-dev.f908067)`（5 点）に更新された。`pdd-verus.yml` [run 47249531046](https://github.com/shinma06/android-replay-buffer/actions/runs/47249531046)（9/9）と `pdd-kani.yml` [run 47249546974](https://github.com/shinma06/android-replay-buffer/actions/runs/47249546974)（6/6）も同一コミットで成功（§8） |

3 OS の配布ゲートは [`release-gate.yml` run 47249541577](https://github.com/shinma06/android-replay-buffer/actions/runs/47249541577)（`workflow_dispatch`、`ref=f9080679…`、`version_label=1.2.0`、`previous_release_tag=v1.1.0`、`allow_missing_previous=false`、試行 1、**10/10 ジョブ成功**、スキップ 0）。以下「GHA」はこの run を指す。`ci.yml` 経由の `release_gate` は U5 の旧版が `early` に固定されるため使わず、`release-gate.yml` を直接起動して、**実際に公開済みの `v1.1.0`** を旧版にした。プレビュータイトルは `Android Replay Buffer v1.2.0`。

GHA の 10 ジョブ: `prepare (version label)`、`build`（ubuntu / windows / macos）、`plugin-verifier (Android Studio 2026.2.2.8)`、`build-and-assemble (release.yml path)`、`gate-linux`、`gate-macos`、`gate-windows (G-M7 real GUI)`、`gate-summary`。

## 2. ゲート判定（G-M1〜G-M9）

最終候補で更新したクラウドゲートと L-1 の実測は §1。G-M5・G-M6 は下記の条件付き判定を引き継ぐ。

| ゲート | 判定 | 要点 |
| --- | --- | --- |
| G-M1 法務・ライセンス・表記・追跡性 | 合格 | §3 |
| G-M2 Plugin Verifier・ユニバーサル ZIP | 合格 | §4 |
| G-M3 3 OS の配布 ZIP コールドインストール | 合格 | §5 |
| G-M4 メディア正しさ・REQ-11・焼き込み実画素 | 合格（性能は値つきで記録。A-1 の保存窓先頭を原点にした場合の境界と、FFmpeg 9.1 の既定 `-f null` の診断に留意点あり、§7・§9） | §5・§7 |
| G-M5 Linux 実環境の IDE（素の Ubuntu 22.04） | 条件付き合格（読込・親付きライフサイクル・L-1〜L-3・CLI / MCP・U5 は合格。ツールウィンドウの対話的なクリック操作と動画は未実施） | §6 |
| G-M6 macOS の IDE とエミュレータ | 条件付き合格（L-1〜L-3・実デスクトップの U5・隔離 IDE の読込とライフサイクル・API 37 エミュレータの E2E・A-2・4.3=A は合格。IDE の GUI 操作は未実施。A-1 は丸めの原点によって結果が分かれる、§7） | §7 |
| G-M7 Windows 実 GUI | 合格 | §5 |
| G-M8 異種クロス監査・オーナー GO | **例外承認済み**（G-M5・G-M6 の条件付き判定と §7 の実測をオーナーが受容。昇格 PR のチェックはマージ前に確認） | §9 |
| G-M9 実旧版からのアップグレード・親付きライフサイクル | 合格（3 OS で実 `v1.1.0` → `1.2.0`、`same_core=false`） | §5〜§7 |
| Verus-First QA（6 層 × 4 シーム） | 合格 | §8 |

### Verus-First QA の層とシーム

層は A `arb-verified`（Verus の無界証明）、B `arb-core`、C エンジン／OS／IO／DEX、D `arbd`、E UX／AX（IDE・トレイ・CLI・MCP）、F 3 OS 配布。シームは X1（層 A ↔ B/C/D、`RS-7`）、X2（Rust ↔ Kotlin/MCP/プロセス）、X3（実機・実画素・AX 外の E2E）、X4（ソース ↔ 3 OS 成果物、`release-gate.yml`）。定義の正本は `docs/proofs/tcb-axioms.md` §1。

| 層 / シーム | 本記録での証跡 | 判定 |
| --- | --- | --- |
| A `arb-verified` | Verus 544 件検証・エラー 0、ミューテーション 470/470 撃墜（§8） | 合格 |
| B `arb-core` | Kani 115、Miri 117（§8）、`verify.sh` の Rust テスト（§3） | 合格 |
| C エンジン／OS／IO／DEX | Kani（`arb-media` 34・`arb-os` 5・`arb-adb` 2）、Miri（`arb-os` shm 5・`arb-media` mp4 5）、3 OS の実バイナリ | 合格 |
| D `arbd` | Kani 10、親付きライフサイクルと L-1〜L-3 の実測（§5〜§7） | 合格 |
| E UX / AX | MCP 10 ツール（3 OS の GHA、Linux・macOS の実プロセス、API 37 エミュレータの実録画）、Windows の GUI 17/17、IDE の読込（Linux・macOS）。IDE の対話操作は未実施 | 条件付き |
| F 3 OS 配布 | 804/804、コールド ZIP、U5（§5） | 合格 |
| X1 | `RS-7`（§8） | 合格 |
| X2 | 共有 JSON 表、`PddContractTablesTest` / `PddUiFeedbackContractTest`、MCP の実プロセス試験 | 合格 |
| X3 | API 37 エミュレータの E2E（macOS）、焼き込み実画素、Windows の実 GUI。物理 USB は未実施（§9） | 条件付き |
| X4 | GHA の 10 ジョブ、コールドの `release-gate-dist`（Linux・macOS で SHA-256 を再照合） | 合格 |

## 3. G-M1: 法務・ライセンス・表記・追跡性

- `check-licenses.py`: 371 パッケージで GPL / AGPL の違反 0 件（準備 PR のローカル実行）。3 OS ZIP とプラグイン ZIP の同梱ファイルと `SHA256SUMS.txt` は `bundle-integrity` で全件照合した（§5）。
- 準備 PR のローカル確認: `core/Cargo.toml` と `Cargo.lock` の 9 クレートが `1.2.0`、release ビルドの警告 0、`upgrade.rs` の SemVer 試験 3 件が合格（minor の 4 行を含む）、`release_manifest.py --self-test` は 125 チェックが合格し、Stable のプレビューが成功。`plugin.xml` の `<change-notes>` は XML として妥当。
- 本記録（`docs/verifications/VER-37-v1.2.0-main-release-gate.md`）は `release_manifest.py` が `docs/verifications/VER-<n>-v<version>-*.md` の命名で自動的に見つけ、Stable の本文へリンクする。
- `./core/scripts/verify.sh`（`fmt`・`clippy -D warnings`・テスト・ライセンス・`RS-1`〜`RS-7`・`pdd-check`・`sara check --strict`・REQ カバレッジ・MCP stdio スキーマなどのゲート）が、本記録を加えた状態で通過する（本 PR で実行）。

## 4. G-M2: Plugin Verifier・ユニバーサル ZIP

- GHA の `plugin-verifier`（Plugin Verifier `1.411`）: Android Studio `2026.2.2.8`（`AI-262.10968.63.2622.16730706`）に対し、`io.github.shinma06.android-replay-buffer:1.2.0-SNAPSHOT` は **Compatible**。実験的 API の使用は 2 件で、どちらも `VirtualFilePreCloseCheck`（`ArbBundlePreCloseCheck` が実装・参照。VER-35 から既知）。検証対象は `1.2.0-SNAPSHOT` としてビルドされたプラグインで、配布する `1.2.0` の ZIP そのものではない（同梱の記述子は `1.2.0`）。
- ユニバーサル 3 OS の `arb-ide-plugin-1.2.0.zip`（SHA-256 `cb8dae43407c…`）。Windows の Gradle は **402 件が成功、失敗 0、skip 0**。

## 5. G-M3 / G-M4 / G-M7 / G-M9: GHA の 3 OS 配布ゲート

3 ジョブ（`gate-linux`・`gate-macos`・`gate-windows`）とも 12 セクションがすべて合格。合計は **804/804**（Linux 269、macOS 270、Windows 265）。セクション別のチェック数:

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
| upgrade-source（実 `v1.1.0` ZIP の展開） | 4 | 4 | 4 |
| upgrade（実 `v1.1.0` → `1.2.0`） | 52 | 52 | 52 |
| tray | 12 | 13 | 11 |
| **合計** | **269** | **270** | **265** |

配布 ZIP のコールド成果物は `release-gate-dist`（artifact ID `15800580458`）。`SHA256SUMS.txt` の 4 ZIP が OK（Linux・macOS はそれぞれ別の環境で再照合した。§6・§7）:

| ファイル | サイズ（B） | SHA-256 |
| --- | ---: | --- |
| `arb-ide-plugin-1.2.0.zip` | 22,055,708 | `cb8dae43407c625dba50ce598f76e9fa93adc8ad235e08e09f129fa51ae6e305` |
| `arb-linux-x86_64-1.2.0.zip` | 30,804,166 | `c868af5731980bb41040ee3f12199e6489c544e7754d6b0d76cc8d89bfc734aa` |
| `arb-macos-arm64-1.2.0.zip` | 28,794,854 | `ab5bdfd0e0d5825ddf43bd6f5597d30f2ba240175135df9f067ef001bcabf869` |
| `arb-windows-x86_64-1.2.0.zip` | 28,400,825 | `058aa151034de7b1d66f64280216403c1cb3bc1ec56632f0768a08c3902693cd` |

`SHA256SUMS.txt` は 371 B。公開済みの `early`（`1.2.0-dev.f908067`）の ZIP はこのコールド成果物とは別のビルドで、本記録の実測にはコールド成果物だけを使った。

### U5: 実 `v1.1.0` → `1.2.0` のその場アップグレード

公開済みの Release `v1.1.0` の `arb-<os>-<arch>-1.1.0.zip` を取得し、本物の旧 `arbd` を先に起動してから新ビルドへ置換した。3 OS とも `same_core=false`（旧 `arbd` と新 `arbd` の SHA-256 が異なる）。旧版は `v1.2.0` の公開後には Release から削除されるため、公開前にこの経路で実測した。

| OS | 旧 ZIP（`1.1.0`）の SHA-256 | 旧 `arbd`（`1.1.0`）の SHA-256 | 新 `arbd`（`1.2.0`）の SHA-256 | PID |
| --- | --- | --- | --- | --- |
| Linux | `e41281a34e4c717bb905cf99ecee709f9e86dfdf2d2054485fb771accbed957d` | `d5ffee6512c4b69e40b02889ea8eeedbfb309ba9efe771f4875f71b905209f61` | `1932f778600fdfa4043e59e40e2fe67601d73ca2e1634ed23283f6548ffbcd06` | `4636 → 4727` |
| macOS | `fdba50967c5ec91dfabb56765ba58ac437131960ad0b159c0a442a39cda50e1b` | `941c80815a2a634b0f6772bc43d51cf189bbd5609e9cd453ca322790079c0d22` | `443d0e89cbc76b8a1b5394b61e6f75f3a9703ac2d73eeb10a241ac49ffafeee4` | `3479 → 3577` |
| Windows | `cfaca1191eeed4f7a3074faebdd5e67490552b5d9269c45feb5384bc571e69cc` | `28cd39698862eec12f6818ae01a143c6fcf39030f6d5c7ac4956b82ae9950b84` | `fb07c536cc801508d6b251c7bc01650709dac1e5d8d357960e1765073bc10ca1` | `4188 → 2200` |

### FHD30 の性能（Suite B）

`[47..=647]` の GOP 途中トリム。単位はすべて ms（`trim+burn` も ms）。各値は 1 回の実測で、CLI 経由のバックエンド。Studio UI の表示遅延とパーセンタイルは測っていない。

| 環境 | GOP | open | filmstrip | scrub | seek | trim | trim+burn |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Linux | 1s | 31.8 | 105.137 | 0.41 | 32.19 | 264.5 | 7884.0 |
| Linux | 5s | 7.7 | 37.169 | 0.376 | 685.107 | 1417.5 | 8836.0 |
| macOS | 1s | 9.3 | 74.653 | 0.227 | 23.765 | 273.1 | 3942.1 |
| macOS | 5s | 13.7 | 48.437 | 0.729 | 1135.117 | 902.5 | 4331.3 |
| Windows | 1s | 15.7 | 91.695 | 0.705 | 33.974 | 269.1 | 7866.5 |
| Windows | 5s | 13.6 | 26.856 | 0.626 | 851.78 | 1466.0 | 9060.1 |

性能バー（open ≤ 1 s、seek ≤ 0.2〜0.5 s、trim ≤ 数秒）に対し、5 s GOP の seek は Linux 685 ms、macOS 1135 ms、Windows 852 ms で目安を超える。VER-36（577.2 / 1000.1 / 1058.0 ms）と VER-35（842〜1063 ms）の同条件と同程度の範囲で、`docs/testing/main-release-gate.md` に従い FAIL ではなく性能指摘として記録する。各条件 1 回の実測のため、差を回帰とは判断していない。

### Windows の追加確認（G-M7）

`windows_gui_evidence.py` は **17/17 合格**: 待機時のスクリーンショット、`arb-tray.exe` の 6 秒間の生存と単一インスタンスのロック、トレイのスクリーンショット、Edge での `share.mp4` と `share-taps.mp4` の再生（映像の平均・分散・差分が非黒）、`win-playback.mp4`（17,127 B）、2 秒と 5 秒の画面フレーム、VLC での `share-taps.mp4` 再生、Media Foundation の `1920x1080`（`duration_s=20`、`position_s=1.04`）。Gradle の Named Pipe 試験を含む全 402 件は skip 0 で合格した（§4）。

### アーティファクト（run 47249541577）

`release-gate-dist` `15800580458`、`release-gate-preview` `15799860558`、`release-Linux` `15798361958`、`release-Windows` `15800985112`、`release-macOS` `15797816046`、`gate-windows-report` `15802185678`、`gate-linux-report` `15799825547`、`gate-macos-report` `15801990030`、`plugin-verifier` `15798066386`、`release-gate-windows` `15803100634`、`gate-fixtures-{macOS,Windows,Linux}` `15797776647` / `15800610131` / `15797777037`。

## 6. G-M5: 素の Ubuntu 22.04（Linux、実 Android Studio）

Devin の Linux ホスト（`swe-2-1-max`、Ubuntu 22.04.5 LTS、カーネル `6.8.0-1060-aws`、`glibc 2.35`、8 vCPU、32,096 MiB、GPU・`adb`・Android SDK・USB 端末なし）で、GHA の `release-gate-dist`（run 47249541577 のコールド成果物）だけを使って検証した。ビルドも push もしていない。

- **成果物の完全性**: `sha256sum -c SHA256SUMS.txt` は外側 **4/4 OK**、ZIP 同梱の `SHA256SUMS.txt` は内側 **12/12 OK**。同梱プラグイン ZIP は外側のプラグイン ZIP とバイト単位で同一。最大 `GLIBC` は `objdump -T` と `readelf -V` の両方で `arbd` が `2.35`、`arb-cli` が `2.34`、`arb-tray` が `2.35`（**`GLIBC <= 2.35`**）。3 バイナリとも `1.2.0`。`arbd` の SHA-256 は `1932f778…`（§5 の新 `arbd` と一致）。
- **L-2（停止中の MCP）**: `initialize` は 0.9 ms（2,103 B）。`arb_status` と `arb_list_bundles` は `isError: true`、`error_code: DAEMON_UNAVAILABLE`、`reason: daemon_not_running`、標準エラー 0 B。**起動された `arbd` は 0**（呼び出しの前と 2 秒後のどちらも 0、ソケットも作られない）。
- **明示起動と MCP `2025-11-25`**: `arb-cli daemon start` は 75 ms（`parent_bound: false`）。`tools/list` は **10 ツール、13,603 B**（上限 13,800 B）。`arb_status` は `recording_control: human_managed`、`buffer.state: empty`、`save.ring_pinned_secs: 0`、`ring_unpinned_secs: 0`、`ring_pin_pressure: false`、`attention: []`（4.3 の新フィールド。`verbose: true` と `arb-cli --json status` も一致）。`arb_list_bundles` は `total_count: 0`。端末なしの構造化エラー（`arb_save` / `arb_save_and_inspect` は `CAPTURE_NOT_RUNNING`、`arb_screenshot` は `OPERATION_FAILED`、バンドル系 4 ツールは `BUNDLE_NOT_FOUND`、出力先を省いた `arb_export_frame_png` は `INVALID_PARAMS`）も確認した。いずれも 9.5 ms 以内、標準エラー 0 B。
- **L-1（`daemon stop` と自動起動クライアント）**: `daemon stop` は 3 ms で `arbd.stopped` を書いてソケットを消した。`arb-cli --auto-start status` は終了 1（停止中のため自動起動しない旨）で `arbd` を復帰させなかった。常駐の `arb-tray --headless --auto-start --poll-interval-ms 100` は、`daemon stop` 後に `arbd` が 127 ms で終了し、**5 秒間（約 50 回のトレイのポーリング）の 100 サンプルで `arbd` の復帰は 0/100**、ソケットも作られず、トレイは生存し続けた。明示的な `daemon start` で復帰した。`arb-tray --auto-start` の新規起動は `arbd.stopped` を消して `arbd` を起動した（SPEC-06 の明示起動の規則）。
- **親付きライフサイクル**（`arbd --exit-on-stdin-eof` の親へ直接シグナル、pidfd で計時、各 3 回）: `SIGTERM` で 22.5 / 22.1 / 42.6 ms、`SIGKILL` で 31.3 / 43.0 / 22.3 ms。標準エラーは `arbd: parent gone (Eof); shutting down`、ソケットは削除、残留プロセス 0。
- **U5（実 `v1.1.0` → `1.2.0`、4 回連続）**: `arb-linux-x86_64-1.1.0.zip`（SHA-256 `e41281a3…`、一致、内側 12/12 OK）の旧 `arbd`（`d5ffee65…`）の稼働中に、`1.2.0` の `start-arb.sh cli status` が「稼働中の arbd を更新します。」を表示して置換した（終了 0、`build_id` `1.1.0:sha256:d5ffee65…` → `1.2.0:sha256:1932f778…`、`parent_bound: false`）。合計は 242 ms（PID `16924 → 16944`）、257.8 ms（`17265 → 17278`、旧 PID は 109.2 ms で終了）、239.5 ms（`17355 → 17368`、95.0 ms）、313.2 ms（`17445 → 17458`、199.4 ms）。後片付けの `daemon stop` は 36 ms、残留 0。
- **実 Android Studio `2026.2.2.8`**（`AI-262.10968.63.2622.16730706`、`xvfb-run`、公式のリリース一覧の `android-studio-rabbit2-linux.tar.gz`、SHA-256 `b47fdcc0703019618a7afd5ad1822cafc5de66bed984640be2977a0fdb538304`）: コールドのプラグイン ZIP で `Loaded custom plugins: Android Replay Buffer (1.2.0)`。**3 回の起動**（744 / 737 / 666 行）で `ERROR` 0、ARB の警告・例外 0。Studio の `java`（PID `18695`）が同梱の `arbd`（PID `19951`、`--exit-on-stdin-eof`、`parent_bound: true`、配布の `arbd` とバイト単位で一致）を起動し、1920×1080 のスクリーンショットは非空白（6,763 色）。**Studio への `SIGKILL` から 113.6 ms で `arbd` が終了**し、ソケットは削除、`arbd.stopped` なし、ARB・Studio・Xvfb の残留 0。
- **L-3（単体 `arbd` の再利用）**: 単体の `arbd`（PID `21591`、`parent_bound: false`）を先に起動し、Studio（`java 21651`）が `arbd.sock` に接続（`ss -xp` で `ESTAB`、所有は `21591`）。2 つ目の `arbd` は起動されず、約 25 秒後も PID `21591`（`parent_bound: false`）のまま。Studio への `SIGKILL`（92 ms）の 5 秒後も `21591` は生存して `status` に応答し、Studio（`java 23539`）の通常終了（`SIGTERM`、`IDE SHUTDOWN` をログ、572 ms）後も `21591` は生存した。`arb-cli daemon stop` で 29 ms で停止し `arbd.stopped` を書いた。残留 0。
- **相違・留意点**:
  - Studio の `SIGKILL` から `arbd` 終了までの 113.6 ms は 1 回の標本。利用統計・サインインのダイアログは `xdotool` で閉じた。
  - 日本語のグリフを描画するため `fonts-noto-cjk` を入れた（VER-36 では未導入で豆腐だった）。
  - 画面の取得は 1 枚の非空白確認で、ARB のツールウィンドウを開いて内容を確認した記録はない。
- **未実施**: ツールウィンドウ内の対話的なクリック操作（バンドルの閲覧・トリム・共有 MP4）と動画、物理 USB 端末・エミュレータ・キャプチャ（端末系は構造化エラーのみ）、実際の通知（D-Bus / `libnotify`）と `arb-tray` の GUI、macOS・Windows の ZIP の実行（SHA-256 の照合のみ）。

## 7. G-M6: macOS arm64 と API 37 エミュレータ（ローカル実環境）

Mac（Apple M5、macOS 27.3、arm64、`codex / gpt-6.2-astra / xhigh` による実施）で、GHA の `release-gate-dist` のコールド成果物だけを使った。ローカルビルド、ブランチ切替、コミット、push は 0。HEAD は作業開始・終了時とも候補と一致。`ARB_DATA_DIR` / `ARB_RUNTIME_DIR` / `ARB_CACHE_DIR` は試験ごとに `/tmp` 配下に隔離した。

- **成果物の完全性**: 外側 **4/4**、`arb-macos-arm64-1.2.0.zip` 同梱の `SHA256SUMS.txt` は内側 **13/13 OK**（同梱の IDE プラグインとの一致を含む）。ネストされたプラグイン ZIP も外側と同じ SHA-256。`arbd` / `arb-cli` / `arb-tray` とも `Mach-O 64-bit executable arm64`、`--version` は `1.2.0`。旧 `1.1.0` の macOS ZIP は `fdba5096…`。
- **L-2**: 実 stdio の `arb-cli mcp`（`2025-11-25`）で `arb_status` を呼ぶと、`isError=true`、`error_code=DAEMON_UNAVAILABLE`、`details.reason=stopped_by_user`、`daemon_running=false`。MCP の終了 0、標準エラー 0 B、前後の `arbd` は 0 件（MCP は `arbd` を起動しない）。
- **L-1（実 GUI トレイ）**: `arb-tray --auto-start`（既定のポーリング 1 秒）を起動し、`cli daemon stop` の後、5.1 秒の観測ループの 26 サンプル（最終 **4.952 秒**）すべてで、トレイ生存・`arbd` 0 件・`arbd.stopped` ありを確認した。明示的な `cli daemon start` で停止記録が消えて `arbd` が応答した。
- **実デスクトップの U5（実 `v1.1.0` → `1.2.0`）**:

| 条件 | 旧 `arbd` → 新 `arbd` の PID | 新版ランチャーの終了まで | 結果 |
| --- | --- | ---: | --- |
| トレイなし、`start-arb.sh cli --json status` | `55730 → 55737` | 477.233 ms | 終了 0、旧 PID 消滅 |
| 旧 `1.1.0` の GUI トレイ（PID `57397`）を残して `start-arb.sh cli status` | `57394 → 57419` | 355.666 ms | 終了 0、同じトレイが新 `arbd` に再接続 |

  `build_id` は `1.1.0:sha256:941c8081…` → `1.2.0:sha256:443d0e89…` で、それぞれの `arbd` のファイルハッシュと一致。ランチャーは「稼働中の arbd を更新します。」を表示し、旧トレイは「arbd が応答を停止しました」→「arbd に再接続しました」と出して再接続した。メニューバーのアイコン表示は目視していない。
- **隔離した Android Studio `2026.2`**（`AI-262.10968.63.2622.17032966`、`/Applications/Android Studio.app`。GHA の `…16730706` より新しいパッチ）: 最小の `.idea` プロジェクトを開いた（ウィンドウを持つ通常の起動）。`Loaded custom plugins: Android Replay Buffer (1.2.0)`、**4 回の起動**の累積ログで `ERROR` 0、ARB 起因の例外 0。親付きの `arbd`（`1.2.0`、`parent_bound=true`、`--exit-on-stdin-eof`、OS の親は Studio、実行パスはプラグイン内の `native/macos-arm64/arbd`）が自動起動した。`kqueue NOTE_EXIT` で計時: `SIGTERM` は Studio PID `56347` → `arbd` PID `56365`、`arbd` の終了まで **463.584 ms**（Studio の終了は 440.242 ms）、`SIGKILL` は `57037` → `57080`、**47.902 ms**（Studio の終了は 21.132 ms）。どちらも終了後に 2 PID が消滅した。
  - **L-3**: 独立の runtime に配布 CLI で単体 `arbd`（PID `57095`、`parent_bound=false`）を先に起動し、Studio（PID `57099`）の UNIX ソケットがその `arbd.sock` に接続したことを `lsof` で確認した。起動前・接続中・Studio の `SIGTERM` の 2 秒後の `hello` はすべて同じ PID・`parent_bound=false`（再利用され、生存した）。
  - 初回の起動（PID `55793`）は、プラグイン読込の後に利用統計のモーダルで停止した。同意せず、隔離プロファイルの設定だけで再起動した。
- **API 37 エミュレータのライブ E2E**（AVD `arb_api37_arm64`、`emulator-5592`、API 37、arm64-v8a、1080×2400、read-only・snapshot なし）: 配布 `arb-cli mcp` の stdin/stdout で `initialize`（`2025-11-25`）と `tools/list` は **10 ツール**。下表の 10 ツールの成功呼び出しはすべて `isError=false`。録画の開始は MCP が受動のため `arb-cli` で行った。

| ツール | 結果 |
| --- | --- |
| `arb_status`（`verbose=true`） | capture は live、connected、audio available |
| `arb_screenshot` | 288×640、`staleness_ms=11797` |
| `arb_save`（25 s） | 映像 142 枚、main ログ 4,130 件、25,000 ms |
| `arb_save_and_inspect` | 別バンドルを保存・検査。146 枚、main ログ 4,132 件、物理 tap 6 件・adbd 注入コマンド 18 件 |
| `arb_list_bundles` | 当時の保存 2 件を列挙 |
| `arb_timeline_overview` | 物理入力 6 件、注入 18 件（tap / swipe / keyevent） |
| `arb_query_logs` | `tag=ARB_GM6_TEST`、**22/22**（`MARKER_0〜5` と `TAIL_0〜15`）が一致、`has_more=false` |
| `arb_inspect_frames` | `mode=single`、`frame_index=18`、288×640 |
| `arb_export_trim` | `full_range=true`（`bundle` と `share_mp4`）、14〜20 秒の `share_mp4`（`burn_taps=true`） |
| `arb_export_frame_png` | `frame_index=18`、288×640、122,917 B |

  - **録画停止後の保存**: `capture stop` の後も `arb_status.capture.buffer` は `state=retained_after_stop`、`can_save=true`、`buffered_secs=88`。`arb_save`（60 s）は `window_anchor=retained_buffer_end`、`job.state=completed`、**163 枚、ログ 4,770 件**。最初の 25 秒の保存には `clock_sync_stale` が 1 件（同期プローブの半幅 54,957,250 ns）と `stream_discontinuity` の警告があった。logcat の完全性は `verified_no_overflow`。
  - **A-2（全区間の派生バンドルのログ）**: 入力の最終フレーム開始（79617939500 ns）から窓終端（79666212745 ns）の間に、anchored / main のログが実際に 1 件あり（時刻 79620045303 ns、`tag=skia`、本文 SHA-256 先頭 16 桁 `a01b9773cc22f892`）、親子で一致した。時刻・タグ・本文・`seq` を含む 19 列で main 全 **4,130 件**を双方向 `EXCEPT`、差分 0。`package_name` 列は派生側 558 件で NULL から補完された。**末尾 1 件のログ（1/1）が保持**された。
  - **タップの焼き込み**（14〜20 秒、`reencode_overlay`）: source 79 枚を 372 枚に分割して 6.000000 s。焼き込みは物理 5 件 + 注入 10 件 = **15 件**で、色の実在をデコードして比較した。物理タップ（元時刻 15.199 秒、ROI `(273,625,15,15)`）の黄色系画素は通常版 0 → 焼き込み版 70、注入タップ（15.168 秒、ROI `(125,205,29,29)`）の水色系は 0 → 178（実画素で確認）。
  - **A-1（保存 MP4 の累積量子化）**: 90 kHz の 1 tick は 11,111.111 ns、半 tick は 5,555.556 ns。実 MP4 と実バンドルの `timeline.sqlite` を比較した。

| 比較の原点 | 境界数 | 最大絶対誤差 | 半 tick 超過 |
| --- | ---: | ---: | ---: |
| 全捕捉を停止後に保存、先頭 IDR、carry-in なし | 200 | 5,444.444 ns（0.4900 tick） | 0 |
| 25 秒の原本、共通の preroll IDR を丸めの原点に使用 | 142 | 5,444.444 ns | 0 |
| 25 秒の原本、保存窓の先頭表示時刻から | 142 | 6,147.778 ns（0.5533 tick） | 6 |

  preroll の IDR を原点にした 142/142 と、全捕捉の 200/200 は、どちらも半 tick 以内（最大 5,444.444 ns）で、全捕捉の先頭 IDR から丸めて先頭表示の丸め値を引く計算は 142/142 の実 packet PTS と一致した。一方で、保存窓の先頭表示時刻を原点とした評価では 142 境界中 6 件（最大 6,147.778 ns、0.5533 tick）が半 tick を超える。これは「保存後の MP4 の先頭から常に半 tick 以内」としては再現できないことを意味する（§9）。秒単位のずれや動画 packet の逆行は観測しなかった。
  - **3 本の MP4 と FFmpeg 9.1**: `video.mp4`（25.000011 s、142 枚、`time_base 1:90000`）、`share.mp4`（同じ映像と AAC LC 48 kHz 2ch の 24.988896 s・1,165 packet）、`share-taps.mp4`（6.000000 s、372 枚、`1:1000000000`、AAC の 6.000000 s・283 packet）。**3 本とも `edts` / `elst` は 0**。FFmpeg の `-enc_time_base:v demux -f null -`（`-v error`）と `-err_detect explode -f md5` は、3 本とも終了 0・標準エラー **0 B**（MD5 は `video.mp4` が `2789277f…`、`share.mp4` が `939c1df6…`、`share-taps.mp4` が `40b7a545…`）。留意点: 既定の `-f null` では DTS の診断が **38 / 38 / 67 件**（`video.mp4` / `share.mp4` / `share-taps.mp4`、反復の展開後）出る（`demux` タイムベースでは 0）。`share-taps.mp4` は `-v warning` で `Discarding format metadata 'iTunSMPB' because a stream is being re-encoded.` の通知が 1 件出る。焼き込み版の AAC は `stts` が `[(1,0),(281,1024),(1,256)]` で、先頭 2 packet の時刻が 0, 0（長さ 0 の priming）、先頭の `Skip Samples=1024`、末尾の `discard_padding=768`。デコードされた PCM は **288,000 samples（6 秒）**で、PTS は厳密増加、逆行 0。全音声 packet が厳密増加という判定には通らない。
  - **4.3=A（pin による圧迫の実遷移）**: 新しい runtime と実エミュレータの録画で、`ArbConfig.ring_policy()` が固定する `D=600 s` を実時間で満たした（byte budget は 256 MiB に下げた。時刻の書換え・模擬チャンク・DB 編集・fault injection は不使用）。テスト専用の出力先に同名のディレクトリを作って保存ジョブを `failed_retryable`（`permanent_destination`）にし、pin を残した。開始時は `ring_pin_pressure=false`、`attention=[]`。観測開始から約 **673.65 秒**後に、`pinned=600 s`、`unpinned=0 s`、pin されたチャンク **2,764** 件、`failed_jobs=5`、`raw_status.ring_pin_pressure=true`、`attention=[failed_jobs, ring_pin_pressure]`（MCP の `arb_status(verbose=true)` の生 IPC 値と照合）。全ジョブを破棄（`discard`）した後は `pinned=0 s`、`failed_jobs=0`、`ring_pin_pressure=false`、`attention=[]`。最後は観測用スクリプトだけを一時停止し、同じ runtime から 5 回目の保存ジョブを発行した（daemon と capture は連続稼働）。
  - 終了処理: `capture stop`、`daemon stop`、`emu kill` を行い、起動した PID の残留は 0 件。試験所有のトレイと Studio も終了した。
- **未実施**: ARB ツールウィンドウ・Running Devices のアクション・バンドルの閲覧とトリム・共有 MP4 の GUI 操作と動画、QuickTime / Chrome での目視再生、可聴音の人による評価、`arb-tray` を有効にした Studio での親付き終了、`arb-tray` のメニュー操作、物理 USB 端末、他 OS。

## 8. 形式検証・Verus-First QA の実績

本節の数はすべて候補 `f9080679` の同一コミットで取得した。

- **Verus**（`pdd-verus.yml` [run 47249531046](https://github.com/shinma06/android-replay-buffer/actions/runs/47249531046)、push、試行 1、**9/9 成功**: 8 レーンと集約ジョブ）: **13 モジュール、544 件を検証、エラー 0**。ミューテーションの撃墜は 8 レーンの互いに素な分割で 59 + 59 + 59 + 59 + 59 + 59 + 58 + 58 = **470/470**（重複 0、取りこぼし 0）。各レーンとも 544 件検証・エラー 0。
- **Kani**（必須 **166 本**、`docs/proofs/tcb-axioms.md` の内訳 `arb-core` 115・`arb-media` 34・`arbd` 10・`arb-os` 5・`arb-adb` 2）と **Miri**: `pdd-kani.yml` [run 47249546974](https://github.com/shinma06/android-replay-buffer/actions/runs/47249546974)（`workflow_dispatch`、試行 1、**6/6 成功**: `miri` と `kani` 5 ジョブ）。Kani は **166/166**（失敗 0）。Miri は **127 件が成功**、失敗 0（`arb-os` shm 5、`arb-core` 117、`arb-media` mp4 5。ignored は `arb-os` shm 7 件と `arb-media` mp4 2 件の計 9 件）。VER-36 の 124 件から `arb-core` が 114 → 117 件に増えた。
- **`RS-7`**（S2C 接合の構造ガード）: 本番の委譲ラッパが証明済みの核を呼び続けること、判定ロジックを別の表記で再実装しないことを毎コミットで検査する（自己試験 `check-architecture.py --self-test` つき）。K8 の共有メモリのレイアウトは今回 Verus の核へ移され、OS 側のラッパーが委譲する。
- **Rust ↔ Kotlin の契約**: 共有 JSON 表（`docs/specs/*-table.json`）を Rust の `pdd_contract_tables` と Kotlin の `PddContractTablesTest` / `PddUiFeedbackContractTest` が同時に検査する。
- **Z3 のシード掃引**は、今回の記録では `f9080679` での再実行を行っていない（CI の正本は上記の `pdd-verus.yml` の 544 件）。

## 9. 保留と未確認の境界

- **G-M8**: 2026-12-04 16:27 JST、オーナーは Gate 4 の結果を確認し、「はい、このまま v1.2.0 公開と 1.3.0-dev 同期まで進める」と例外承認した（Orca Item #35、イベント `e851`）。対象は、物理 USB、Linux・macOS の IDE 対話操作と動画、macOS の QuickTime・Chrome での目視再生の未実施、および §7 の A-1 の保存窓先頭基準での最大 0.5533 tick と焼き込み版の `iTunSMPB` 通知。G-M5・G-M6 の実測範囲は §6・§7 に記した。昇格 PR の必須チェックはマージ前に確認する。GitHub のルールセットは、本記録の作成時点で `develop-pr-required` と `main-pr-required` がどちらも必須チェックに `test`・`os-parity (macos-latest)`・`os-parity (windows-latest)` を要求している（VER-36 では `main-pr-required` は `test` だけだったが、今回は解消されている）。ゲートの定義にある `Entire Gates` はルールセットの必須チェックではなく、昇格 PR で個別に緑を確認する。
- **A-1 の原点（G-M6）**: 保存された 25 秒 MP4 の保存窓の先頭表示時刻を原点にした評価では、142 境界中 6 件（最大 6,147.778 ns、0.5533 tick）が半 tick を超える。preroll の IDR を原点にした 142/142 と、全捕捉の 200/200 は半 tick 以内。リリースノートにも、半 tick の上限が適用される丸めの原点と、保存窓の先頭から測った実測値を併記した。
- **G-M5 / G-M6 の IDE の GUI 操作**（ARB ツールウィンドウでの対話操作、Running Devices のアクション、GUI でのバンドルの閲覧・トリム・共有 MP4 出力）と**動画証跡**。Linux ではスクリーンショットで Studio の画面が非空白なことを確認しただけ、macOS では GUI 操作を行っていない。本記録の IDE の確認はプラグインの読込、親付きライフサイクル、L-3 までで、対話的なクリックの証跡は含まない。
- **物理 USB 端末**（Android 9 / 13 以上の実機パネル・音声、Running Devices の物理ミラーリング）。録画・音声はエミュレータ（API 37）での確認にとどまる。任意の手順は `docs/testing/work-device-smoke-checklist.md`。
- **人の目による再生**: QuickTime / Chrome での macOS の目視再生と、可聴音の人による評価。
- **署名なし配布の初回起動時の OS 警告**（macOS Gatekeeper、Windows SmartScreen）。コード署名は含まない。手順は `docs/testing/first-run-os-permissions.md`。
- **FFmpeg 9.1 の既定 `-f null` の DTS 診断**（§7、38 / 38 / 67 件）と、`share-taps.mp4` の `iTunSMPB` の通知、長さ 0 の AAC の priming packet。`-enc_time_base:v demux` と `-err_detect explode -f md5` では 0 B で、デコードエラーではないと判断した。根本原因の切り分けと `1.1.0` との比較は未実施。
- **プラグインの Plugin Verifier** は `1.2.0-SNAPSHOT` のビルドに対する結果（§4）。
- **5 s GOP の seek** は 3 OS とも性能バーを超える（§5）。各条件 1 回の実測で、パーセンタイルは測っていない。
- Windows と Linux の GUI は CI と Devin の VM 上の確認で、実機デスクトップではない。Linux の Studio は `xvfb-run` 上、macOS の Studio は隔離環境で最小のプロジェクトを開いて確認した。3 OS の U5 の旧版は公開済みの `v1.1.0` だが、Linux・Windows の実デスクトップでの `arb-tray` を含む U5 は GHA の自動検証のみ（macOS は実デスクトップでも実測した）。
