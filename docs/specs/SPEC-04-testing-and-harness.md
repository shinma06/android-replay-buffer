---
id: SPEC-04
type: spec
name: 性質の証明・自動検証と実環境の合格条件
satisfies:
  - REQ-03
  - REQ-04
  - REQ-07
  - REQ-08
  - REQ-11
  - REQ-13
  - REQ-14
---

# SPEC-04 性質の証明・自動検証と実環境の合格条件

## 五層の証拠 [実装済み]

不具合報告には、操作前の状態・入力・観測結果・対象コミットを添え、該当する仕様の条件と照合する。以下の層はそれぞれ検査対象が異なる。証明の対象外の環境を「合格」と報告してはならない。

| 層 | 検査するもの | 観測できる失敗 |
| --- | --- | --- |
| 1 Kani | 記号入力について純粋計算や有界スライスの性質を検査。必須 166 本、拡張 0 本。crate 別の実測は [TCB 台帳 §1.7](../proofs/tcb-axioms.md#kani-inventory) に記録する | 窓の端点、算術のあふれ、誤った状態遷移などを反例で特定 |
| 2 Stateright | 複数主体の操作順序をモデル内で全探索。S1 親と所有、S2 pin／回復／GC、S3 取得世代・圧迫・ドレイン、S4 viewport／出力、S5 クラッシュ、S6 再生・接続、S7 トリム操作 | 保護中の削除、古い応答の適用、復旧・解放の取り残し。S5 の仮定は TCB-16 |
| 3 Proptest・Miri・共有 JSON | G1 カタログ、G2 リングの障害回復、G3 MP4、G4 複数ストリーム、G5 永続ジョブ等の互換、G6 ADB ワイヤ、G7 SHM レイアウト、G8 音声。M1 は SHM のメモリ操作、M2 は純粋ドメインと MP4 パーサ | 生成した入力を縮小して再現する。共有表・トレースで言語間や公開 wire と実際の実行結果のずれを検出 |
| 4 構造ガード | Kotlin の KON-1〜7、Rust の RS-1〜7。依存方向、OS 境界、RPC 呼び出し、共有方針の再解釈、検証済みカーネルへの委譲の維持（RS-7）を制限 | 個別の画面テストが成功しても、UI が独自に音声非対応・保存成功を判定すれば違反 |
| 5 TCB 公理台帳 | TCB-01〜31。OS の意味、SQLite、実デコーダ、JVM、端末・OEM、モデルと本番実装の対応など、上の証拠が依存する仮定を記録 | 仮定が外れる事例は実機、I/O テスト、実プロセス等で確認し、未解決を残す |

K1・K2 は時間窓と選別、K3 は時計、K4 はリング、K5 は状態遷移、K6・K7 は入力座標と軌跡、K8 は SHM、K9 はワイヤ・MP4、K10 は VFR 時間軸、K11 は音声方針、K12 は GOP 予算、K13 は VFR 実時間トリムの正長・時間保存・各時刻の表示同値・不正入力拒否・ティック量子化、K14 は被覆台帳と静止画面の引き継ぎ（被覆がなければ引き継がない、窓前で最も遅いフレームだけ、boot・セッション・寸法の不一致を選ばない、被覆時間は窓長以下で単調、ビーコンは途絶前だけ延長）を対象とする。実 MP4 の切り出し、timescale 切替、デコード結果は G3 とメディア統合試験で確かめる。K21 はタップを含むクロップ矩形を正の `u32` 寸法全域で検証する。K23 は `arb_inspect_frames` の JPEG タイル寸法が正の `u32` 全域で 1 以上・長辺 1,024 px 以下に収まり、収まる画像は不変で、溢れ・0 除算がないことを検証する（短辺の丸めは Verus の `tile` と proptest）。K22 は同期プローブ・旧バンドル推定の時計差の算術、ずれの符号、不確かさの非負性を検証する。K24 は録画中の保存窓終端の単調性、停止後の保持終端の包含、空リングの拒否、全入力域での飽和演算を検証する。検証済み入力幅・スタブ・信頼境界は各 ID の台帳行に従う。[PDD 台帳](../proofs/tcb-axioms.md)・[Kani／Miri ワークフロー](../../.github/workflows/pdd-kani.yml)

### 共有表の読み手と非空虚性

端末選択・音声・操作結果の表は Rust と Kotlin が読み、状態・原因の変更ではまず表の該当行を更新する。MCP ツール表は Rust の公開スキーマ生成・入力検証と stdio 契約テストが読む。S6 の 16 トレースは Stateright と Kotlin の本番時計・viewport セッションの対応を検査する。S7 は 4,656 状態を探索し、再生位置の追従・リリース時の量子化・中断時のプレビュー残留の 3 変異で反例を得る。22 トレース・122 ステップを Kotlin の本番コントローラー・選択処理・描画座標変換で再生する。実画面のイベント配送は実 IDE の受け入れ対象。[S7 モデル](../../core/crates/arbd/tests/pdd_stateright_trim_s7.rs)・[共有トレース](studio-trim-s7-traces.json)・[Kotlin リプレイ](../../ide-plugin/src/test/kotlin/io/github/shinma06/arb/ui/PddS7StudioTrimTraceReplayTest.kt)

条件を取り除くなどの変異を入れ、期待する反例が出ることを確認する。S6 では到着フレーム時刻の書き戻し、失効した失敗応答の受理、再取得中の reader 解放漏れが対象。全状態数だけで非空虚性の証拠としない。Kani の到達性・変異は実施した個々のハーネスの範囲で評価する。[S6 モデル](../../core/crates/arbd/tests/pdd_stateright_playback_s6.rs)・[共有トレース](playback-s6-traces.json)

S1〜S3 は X2 の継ぎ目として、モデルの実行であることを検査した共有トレースを Rust の本番コードで再生する。各トレースは各ステップでモデルの操作が有効であること、すべての `always` 性質が成り立つこと、期待値がモデル自身の射影と一致することを検査する（`ARB_BLESS_TRACES=1` で再生成）。再生では各ステップの後に本番の観測を比較する。モデルが禁じる操作は本番も拒否し、状態を変えないことを確かめる。S1 は 9 トレース・72 ステップを、同じ `ArbPaths` 上の実 `DaemonServer`（単一インスタンスロック、`system.shutdown_for_handover`、親 EOF の停止、クラッシュの事後録画、`arb-cli daemon stop` の停止の記録）で再生する。同じトレースを Kotlin でも、実 `ArbdProcessManager` と実 `arbd`・`arb-cli` プロセスで再生する（起動の判断 `planStart`、引き継ぎの要求、親付きの起動、`closeLifecycle`、stdin を閉じるだけの親の死）。IDE の版の判定は各ステップで確かめ、正常な同版デーモンを置き換える計画が出ないことを検査する。S2 は 11 トレース・141 ステップを実 `RingStore`・SQLite カタログ・`AtomicStagingDir` で再生する（pin 留めと 2 段階保存、GC の印と再確認、リース、旧形式の読み取り専用）。第 1 段階は本番の `phase1_pin` が書く保存パラメータを書いてから pin 留めし、再起動は `DaemonServer::start` と同じ `recover_saves_on_startup` を通す。SQL 確定前に落ちた保存も、再試行可能な保存として残ることを確かめる。親ディレクトリの `fsync` 失敗は公開済みとして分類され、登録まで進むことを確かめる。S3 は 5 トレース・27 ステップを `CapturePipeline` の世代付き API で再生する（古い世代の無視、見張りの断絶記録、ストレージ圧迫、シャットダウン）。各モデルには 3 つ以上の変異を入れ、検査器の反例を得る。S1 はロックの非排他、作業中の引き継ぎ、EOF の無視、停止の記録を無視する自動起動、正常な同版デーモンの置き換え。S2 は pin 留めチャンクの退避、再確認なしの削除、回復時のステージング残留。S3 は古い worker の受理、断絶なしの見張り、シャットダウン後の取得継続。本番側にも対応するずれ（2 台目のロック無視、強制引き継ぎ、EOF 無視、停止の記録の無視／コミット時の pin 解除、古い印からの削除、起動時回復の省略／現行世代での古い worker 事象、断絶なしの見張り、停止なしのシャットダウン）を入れると、再生が観測の不一致か拒否漏れとして失敗することを確かめる。Kotlin の S1 再生は、正常な単体デーモンの置き換え（旧規則）、所有しないデーモンの停止、親付きでない起動の 3 つのずれを観測の不一致として拒否する。Rust の再生では IDE 側の操作（Kotlin の監督、ウィンドウ、kill -9）を no-op とし、Kotlin の再生がそれらを実行する。実行中の作業（`busy`）は端末が要るため Rust の再生だけが確かめる。S3 の接続・切替・自動接続モデル（`AttachModel` 3 トレース・21 ステップ、`StartModel`/S3b 6 トレース・57 ステップ）も実 `arbd` プロセスと `fake_adb` で再生し、古い接続の破棄、端末切替の永続化、再起動の引き継ぎ、typo 拒否、DS-07 固定維持、停止による待機開始の取消しの 6 種のずれを拒否することを確かめる。[S1 トレース](lifecycle-s1-traces.json)・[S2 トレース](storage-s2-traces.json)・[S3 トレース](capture-s3-traces.json)・[S3 接続トレース](capture-s3-attach-traces.json)・[S3b 開始トレース](capture-s3b-start-traces.json)・[再生ハーネス](../../core/crates/arbd/tests/pdd_replay)・[Kotlin の S1 再生](../../ide-plugin/client-core/src/test/kotlin/io/github/shinma06/arb/integration/PddS1LifecycleTraceReplayTest.kt)

`check-mcp-trim-schema.py` は `verify.sh` と CI の 3 OS が毎回実行する（[固定版の Python パッケージ](../../core/scripts/mcp-schema-requirements.txt)を専用の仮想環境へ入れる [`check-mcp-schema.sh`](../../core/scripts/check-mcp-schema.sh) 経由）。実 stdio で 4 版を交渉し、各版の `tools/list`（13,800 バイト以下、`outputSchema` なし、全ツール `destructiveHint: false`）の 10 `inputSchema` と、`resources/read arb://schemas/{tool}` で取得した 10 `outputSchema`（4 版で 40 件）、外部参照なしの Draft 2020-12、未知名・パストラバーサルと撤去した 11 ツール名の `-32602`、`arb_status` の通常形と詳細形のトップレベル形状、2 形式の実時間書き出しを検査する。`ArbBrandingGuardTest` は IDE の表示・メタデータに加え `docs/*.md` と `docs/specs/` 以下の全 Markdown を走査する。[スキーマ検査](../../core/scripts/check-mcp-trim-schema.py)・[表示名ガード](../../ide-plugin/src/test/kotlin/io/github/shinma06/arb/ide/ArbBrandingGuardTest.kt)

通常の単体テストは実装の入口、過去データの回帰、OS・IPC・FS 障害注入に使う。実 SQLite、実 IPC、外部プレイヤー、デバイスの動作をモデルだけで代用してはならない。[統合試験](../../core/crates/arbd/tests)・[端末スモーク](../testing/work-device-smoke-checklist.md)

## PR と配布の判定 [実装済み]

`./core/scripts/verify.sh` の 11 段は fmt、clippy、workspace test、ライセンス、構造（RS-1〜7 と自己試験）、PDD Kit の自己試験と静的ゲート、`sara check --strict`、REQ 全件の下流 SPEC 照合、配布物生成の自己試験、MCP の実 stdio スキーマ検査。Gradle の `PddContractTablesTest`・`PddUiFeedbackContractTest`・Konsist は Kotlin 側。通常 PR の必要結果は `test`、macOS／Windows の `os-parity` と Entire Gates。週次・手動等の Kani／Miri は通常 PR の 4 チェックとは別に記録する。[検証スクリプト](../../core/scripts/verify.sh)・[CI](../../.github/workflows/ci.yml)

| 配布ゲート | 必要な証拠 |
| --- | --- |
| G-M1、G-M2 | OSS 表記・同梱ライセンス、タグ／バイナリ版・Plugin Verifier |
| G-M3、G-M4 | 3 OS のクリーン展開とハッシュ・実行権限、Suite B のプレイヤー／焼き込み実画素・性能 |
| G-M5、G-M6 | Linux の実 IDE と、macOS の実 IDE＋端末またはエミュレータで操作 |
| G-M7 | Windows のパイプ認証・ネイティブトレイ・プレイヤー等の実 GUI |
| G-M8、G-M9 | 異種監査・オーナー承認と、旧配布物からの設定・カタログ・保存物・デーモン更新互換 |

`release-gate.yml` は 3 OS の配布物検査等を実行する。G-M5／6 の実環境記録、G-M8 の承認も含め、同一候補コミットでどのゲートを通ったかを残す。[ゲート別の合格条件](../testing/main-release-gate.md)・[配布ワークフロー](../../.github/workflows/release-gate.yml)・[VER-34](../verifications/VER-34-main-release-gate.md)

## 実エミュレータからのブラックボックス検証

実 AVD を起動し、人間役のハーネスが IDE・`arb-tray`・`arb-cli` で端末選択と録画開始・停止を行う。外部クライアントの `arb-cli mcp` からは初期化・ツール列挙 → 画面変化・ログ発生 → 保存と調査 → フレーム照合 → 共有動画・フレーム PNG の書き出しの順に操作する。エージェントが受け取った ID・尺・件数・エラーを、保存ファイルの再生尺、実画素、カタログ行と比較する。タッチはカーネルに届く操作かを記録する。観測した差は仕様番号・前提・再現入力とともに記録し、修正後に同じ入力で再実行する。

過去の API 37 AVD 実走は当時の 17 ツール構成での記録。現行の 10 ツールに対する実 stdio の合成データ試験や、API 28／33 の USB 実機・OEM・IDE 受け入れとは対象が異なる。[VER-31](../verifications/VER-31-pre-develop-acceptance-e2e.md)・[複数 OS 試験手順](../testing/devin-multi-os-test-plan.md)

## 仕様 vs バグ

| 観測 | 判定 |
| --- | --- |
| Rust が成功し Kotlin の同じ契約行が不一致 | クライアント間の契約違反。片側の期待値だけ変更して合格にはできない |
| S5 は成功、デーモン再起動後に同じクラッシュが再保存 | 同一 logd 記録の再配信ならバグ。boot 修飾付きジョブ ID で抑止する（TCB-16） |
| `verify.sh` 成功、物理端末は未実施 | 自動検証合格。USB 実機の成否は未判定 |
| S6 の遅延フレームで時計が逆戻り | 実装バグ。該当順序の共有トレースを照合する |

起点は Trail #96、配布は #117・#122・#124、五層と証明昇格は #121・#123〜131・#138・#142・#144〜149、MCP 実契約は #153／PR #556。実験 Trail の結果を採用済みと判定するには統合コミットの有無を確認する。

K25 は VFR 焼き込み区間を分割する各ステップについて、正長・単調増加・残り尺の保存・終端一致を記号検証する。実ファイルの stts と末尾の復号画像は Rust 回帰試験で確認する。
