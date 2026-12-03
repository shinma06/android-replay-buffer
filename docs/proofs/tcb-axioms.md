# Verus-First アプリ層 QA 標準と TCB 公理台帳

この文書は、ARB のアプリ全体を **アプリ層 A〜F × 層横断シーム X1〜X4 × 直交マルチハーネス** で検証する標準（Verus-First App-Layer QA）と、検証できずに信頼している前提（TCB: Trusted Computing Base）の台帳である。純粋な判定核は Verus で任意長・全整数域を証明し（AL-4）、上位の層は失敗モードが直交するハーネスを重ねる。証明は本番コードそのもの、または本番状態遷移を忠実に線形化したモデルを対象とし、空疎な前提（`kani::assume(false)` など）は使わない。ある手段が証明できない前提は §4 の TCB-01〜28 に必ず記録し、別のハーネスで閉じる。

数値と状態の基準は `develop` `1fd887bc`（2026-12-03）。日常の運用手順は [AGENTS.md](../../AGENTS.md)、Verus の手順は [PDD Kit](../pdd/README.md)。

## 1. Verus-First アプリ層 QA 標準

### 1.1 アプリ層 A〜F とマルチハーネス

層は責務・依存方向・I/O 境界・失敗モードで分ける（[SPEC-01](../specs/SPEC-01-architecture.md) と 1 対 1）。1 つの層に複数のハーネスを、**異なる失敗モードを別の手段で挟み撃ちする形**で重ねる。同じ失敗モードを弱い手段で二重に払う重複（例: Verus が任意長で証明した整数核への網羅 UT や `kani-extended` の未証明群）は置かない。

| 層 | 対象 | 主保証 | 直交して重ねるハーネス |
|---|---|---|---|
| **A** 純粋ドメイン判定核 | `arb-verified`（依存は `vstd` のみ、`forbid(unsafe_code)`、`f32`/`f64`・I/O・時計・OS 分岐なし）。リング退避・pin 予算、時刻選別・保存窓、映像先頭の復号性、タイムライン・トリム・量子化・焼き込み境界 | **Verus 無界証明（AL-4）**: 任意長・全整数域・停止性 | 意図書 `docs/pdd/INTENT-*.md` の人間承認、`pdd-check.py` の反則封鎖、ミュータント 100% 撃墜、軽量 Kani による異種ソルバ交差（Z3 の TCB-25 への保険）、Miri |
| **B** コアドメイン・ポリシー・契約 | `arb-core`（DTO・`serde` 互換・`f64` 座標・時計写像・音声方針・クラッシュ解析・状態遷移表） | Kani の `f64`・有限状態表（AL-3）。整数判定は A へ委譲（S2C = 0） | `RS-7`、Proptest（G5・G9）、Miri（M2）、構造ガード RS-1・RS-3・RS-5。次段の Verus 昇格候補は K14・K3・K22 |
| **C** エンジン／OS・IO・デバイス境界 | `arb-os`・`arb-storage`・`arb-media`・`arb-adb`・`device-agent` | Kani のバイト／ビット境界（K8・K9・K21）、Miri（M1・M2）、Proptest の障害注入（G1〜G3・G6〜G8）（AL-3 / AL-2） | `RS-7`（`ring.rs`・`timeline.rs` の委譲維持）、RS-1〜RS-4、`device-agent` の `ProtocolTest`・`Aos9CompatTest`、スケール試験 A05 |
| **D** デーモン統合・マルチクライアント制御 | `arbd` | **Stateright S1〜S5 の全インターリーブ（AL-3）** | `RS-7`（`capture.rs`・`trim_range.rs`）、Proptest（G4・G5）、実プロセス・実 IPC 結合、スケール試験 A06、RS-3・RS-5 |
| **E** UX（IDE・Tray）／AX（CLI・MCP） | `ide-plugin`・`client-core`・`arb-tray`・`arb-cli`・MCP 10 ツール | Stateright S6・S7 と共有トレースの本番 Kotlin 再生（AL-3 / AL-2） | Konsist KON-1〜7・`ArbBrandingGuardTest`、共有 JSON 契約表、実プロセス・stdio 結合、実 IDE・実トレイ、外側ブラックボックス AX |
| **F** 配布・パッケージング・実運用環境 | 3-OS ZIP・IDE プラグイン ZIP・`ci.yml`・`release-gate.yml`・`release.yml` | 3-OS 実配布ゲート G-M1〜G-M9（AL-1） | 3-OS 継続 CI、素 OS・隔離 Android Studio の実動（G-M5・G-M6）、公開物の独立再検証 |

### 1.2 層横断シーム X1〜X4

各層が単体で完全に証明されても、継ぎ目が緩めば壊れる（実例: Kani で検証済みの退避計画を本番のリングが呼ばなかった S2C 乖離、単体テスト 803 本と Kani 163 本をすり抜けた `stts` の 4294967295 欠損）。継ぎ目は独立した保証対象として固定する。

| シーム | 跨ぐ層 | 防ぐもの | ハーネスの組合せ |
|---|---|---|---|
| **X1** S2C 接合 | A ↔ B・C・D | 証明済み核と本番の乖離（二重実装、ラッパでの条件改変、列の順序ずれ） | **`RS-7`**（委譲ラッパの呼び出し必須・再実装禁止）、公開 API を通す Kani の異種交差（K1・K2・K4・K10・K13・K15・K24・K25）、Proptest G2・G3・G4、異種モデルの監査 |
| **X2** 言語・プロセス境界 | C・D ↔ E | Rust と Kotlin/MCP の間のプロトコル・状態分類・SHM 配置・エラー意味論・親死挙動のずれ | 共有 JSON 契約表（`docs/specs/*-table.json`）、Stateright S6 の共有トレース実 Kotlin 再生、実バイナリ IPC 結合（`ArbdRealIntegrationTest`・`ArbdParentBoundLifecycleTest`・MCP 4 版 stdio）、RS-5・KON-6 |
| **X3** 実デバイス〜実出力 | C（DEX・ADB・コーデック）↔ D ↔ E | モック・単体・Kani を通っても、実端末・実プレイヤーで画欠損・座標ずれ・時刻ずれ・AX 摩擦が出る | API 37 実エミュレータ E2E、独立 `ffprobe`/`ffmpeg` による実復号画素の検証、外側ブラックボックス AX |
| **X4** ソース〜3-OS 配布物 | A〜E ↔ F | 開発機では動くが、公開 ZIP・素 Linux・Windows GUI・旧版更新・Android Studio で壊れる | `release-gate.yml`（Plugin Verifier・GLIBC 上限・実旧版からの更新 U5・Windows GUI）、素 Ubuntu 22.04 と隔離 AS の実動、公開 ZIP と `SHA256SUMS.txt` の独立再検証 |

### 1.3 保証レベル AL-4〜AL-0

| レベル | 求める保証 | 対象 | 手段 |
|---|---|---|---|
| **AL-4** 無界演繹 | 任意長・全整数域・停止性、S2C = 0、反則 0、ミュータント 100% 撃墜、意図書の人間承認 | 破れるとデータ消失・誤証跡・黙った切り捨てになる純粋判定核（REQ-04 のリング保護、時刻 3 値選別、トリム・量子化・焼き込み、映像先頭の復号性） | 層 A の Verus + `pdd-check.py` + X1 |
| **AL-3** 全網羅有限・メモリ安全 | 全インターリーブの Safety・Liveness・到達性、ビット厳密な全探索と `cover!`、UB・データレース 0 | 並行競合・クラッシュ順序、IEEE-754 `f64`・生バイト列パーサ、`unsafe` の SHM | Stateright S1〜S7、Kani 必須集合、Miri M1・M2 |
| **AL-2** 構造強制・実障害標本・契約一致 | 構造違反 0・GPL 0・仕様孤児 0、実外部資源への障害注入で 0 失敗、言語間契約の完全一致、スケール非退行 | 層境界・非干渉 MCP・S2C ラッパ純粋性、実 SQLite/FS/破損 MP4/分断 ADB、Rust↔Kotlin/MCP 契約、大量データ | RS-1〜RS-7、KON-1〜7、`sara`、Proptest G1〜G9、共有 JSON 表・トレース再生、A05・A06 |
| **AL-1** 実環境・実配布物・外側体験 | 実バイナリ・実 OS・実 IDE・実エミュレータ・実復号画素・実旧版更新・外側 AX で合格 | TCB 公理の実環境での成立（§4 の (b)(c) 列）、人間の UX・AI の AX | 回帰・結合テスト、`release-gate.yml`、素 OS・隔離 AS の実動、外側ブラックボックス AX |
| **AL-0** 明示的未検証 | 検証済みと偽らず、`VER-XX` に誠実に列挙 | 物理 USB の実挿抜、自己署名配布物の初回 OS 警告、ベンダー IDE の内部実装 | `docs/verifications/VER-*.md` の未検証境界とリリースノート |

### 1.4 失敗モード × 直交ハーネス

| # | 失敗モード | 層・シーム | 主保証 | 直交する補強 | 置かない重複 |
|---|---|---|---|---|---|
| 1 | 境界の off-by-one・桁溢れ・任意長のドリフト・pin 保護破綻 | A・X1 | Verus（AL-4） | `pdd-check` 反則封鎖、ミュータント 100%、軽量 Kani 交差 | 同じ整数核への `kani-extended` 未証明群・網羅 UT |
| 2 | 仕様の空虚化・都合のよい前提・反則属性のすり抜け | A | `pdd-check.py` + ミュータント 100%（AL-4） | 異種モデルの監査、意図書の人間承認 | `verus --no-cheating` 単独への依存 |
| 3 | `f32`/`f64` の NaN・±∞・丸め、生バイト列パーサの panic・OOM | B・C | Kani（AL-3） | Proptest の破損入力（G3・G6）、Miri M2 | `f64` を Verus へ無理に移すこと |
| 4 | 並行競合・デッドロック・クラッシュ順序・親死後の残留 | D・E・X2 | Stateright（AL-3） | 共有トレースの実コード再生、実プロセスの親死 EOF 結合 | `sleep` 頼みのタイミング UT |
| 5 | `unsafe` の UB・Stacked Borrows・SHM のデータレース | C | Miri M1・M2（AL-3） | RS-3（`forbid`/`deny` の隔離）、SHM レイアウトの Kani K8 | 許可ファイル外への `unsafe` の拡散 |
| 6 | 実 SQLite WAL・FS 満杯・途中クラッシュの破損・性能劣化 | C・D | Proptest 障害注入 G1・G2（AL-2） | スケール試験 A05・A06、S2C = 0 の委譲 | モックだけの FS 試験で実ディスクを代替すること |
| 7 | S2C 乖離・Rust↔Kotlin/MCP 契約ドリフト・層越境・非干渉違反 | X1・X2・B〜E | 構造ガード RS-1〜RS-7・KON-1〜7（AL-2） | 共有 JSON 表、実 IPC・MCP 4 版の結合 | 参照実装だけ証明して本番に手書き複製を残すこと |
| 8 | OS 差・実コーデックの画欠損・実端末・実 IDE の起動異常 | C・E・X3 | 3-OS CI + API 37 実エミュレータ + `ffprobe` 実画素（AL-1） | 隔離 AS の起動・強制終了、素 Ubuntu 22.04（G-M5） | モック応答やコンテナのメタデータで実復号画質を判定すること |
| 9 | 配布物の破損・glibc 超過・旧版更新の失敗・IDE 非互換・GPL 混入 | F・X4 | `release-gate.yml` G-M1〜G-M9（AL-1） | `check-licenses`（AL-2）、公開 ZIP の独立 SHA-256 照合 | ビルド環境のバイナリだけで配布 ZIP の検証を省くこと |
| 10 | 実装者バイアスによる UX/AX の劣化（トークン肥大・誤誘導・発見性） | E・X3 | 外側ブラックボックス AX 採点（AL-1） | MCP 非干渉規約（RS-5）、実配布 ZIP の直接実行 | 実装や仕様を見せたチェックリスト QA での代替 |

### 1.5 変更の種類とハーネスの選び方

変更は ① どの層 A〜F か ② どのシーム X1〜X4 を跨ぐか、の 2 点を特定し、対応するハーネスをまとめて更新する。

1. **純粋な整数・列・状態の判定（層 A）**: 追加もバグ修正も `arb-verified`（Verus 証明 + 意図書 + バグを再現するミュータント）が主保証で、本番側は単純委譲する（X1）。バグ修正は層 A へ昇格できないかを先に調べる。層 B〜D に網羅 UT を積まない。
2. **`f64`・バイトパーサ・`unsafe`（層 B・C）**: Kani（`kani::cover!` 付き）、`unsafe` は Miri、実ファイル・破損入力は Proptest。出力が下流へ渡るなら X3（`ffprobe`・実復号）で閉じる。
3. **複数クライアント・非同期・クラッシュ回復・ライフサイクル（層 D・E）**: Stateright（Safety・Liveness・到達性）を更新し、Rust↔Kotlin を跨ぐなら X2（共有トレース・共有契約表・実プロセス結合）も更新する。
4. **UI・MCP・配布（層 E・F）**: KON-*/RS-5 と実プロセス・stdio 契約。体験を変えるなら X3、配布経路を変えるなら X4 を必須とする。

### 1.6 ゲートと恒久規律

| ゲート | タイミング | 内容 |
|---|---|---|
| 1 ローカル | コミット前 | `core/scripts/verify.sh`（`fmt`・`clippy -D warnings`・`cargo test`・ライセンス・RS-1〜RS-7 と RS-7 自己試験・`pdd-check --self-test`/`--static-only`・`sara check --strict`・REQ→SPEC）。`arb-verified` を変えたら `pdd-check --verify --mutations` |
| 2 毎 PR | 全 PR | `ci.yml`（`test`・`os-parity (macos-latest)`・`os-parity (windows-latest)`）、`pdd-verus.yml`（対象変更時）、`Entire Gates`（未解決の finding・thread が 0）、異種プロバイダの独立監査 |
| 3 週次・証明変更 | 週次、`develop` への証明変更の push、リリース前 | `pdd-kani.yml`（Kani 必須集合 + Miri M1・M2。`arb-verified/**` の変更も監視）。`kani-extended` は Verus への移管完了で廃止する |
| 4 `main` リリース | `vX.Y.Z` | `release-gate.yml` 全ジョブ、素 Ubuntu 22.04 + 実 AS、macOS 実 AS + API 37、大型 UX 変更は外側 AX、一次記録 `VER-XX`、公開物の独立再検証 |

1. **未証明ゾンビ枠の禁止**: 形式ハーネスがタイムアウトしたら、任意枠へ放置せず「層 A の Verus へ昇格」「定義域を明示して必須化」「TCB 公理として下位のハーネスへ委譲」のどれかを決断する。
2. **フレーク 0**: 固定の短い待ちと `sleep` 依存を置かず、イベント・完了条件の待ちと余裕のある上限に統一する。
3. **非空虚性の機械維持**: 層 A はミュータント 100% 撃墜、Kani は `kani::cover!`、Stateright は到達性と共有トレースの変異反例。
4. **UT 肥大化ブレーキ**: 層 A で無界証明した純粋関数に網羅ケース UT を足さない。UT は実プロセス・OS 境界、過去バグ 1 件 1 本、代表スモーク、性能退行に絞る。
5. **S2C ゼロ劣化の自動監視**: `RS-7` が委譲ラッパへの判定ロジックの逆流を毎コミットで遮断する（§2.4）。
6. **外側と内側の分離**: 外側ブラックボックス AX の評価者にコード・仕様・デバッグを混ぜず、体感 AX の一次回収に責務を絞る。

### 1.7 現況（`develop` `1fd887bc`、2026-12-03）

| 項目 | 値 |
|---|---|
| Verus（`arb-verified` の `smoke`・`ring`・`video_commit`・`select`・`timeline`） | **257 verified / 0 errors / 反則 0**（`pdd-check.py --verify`） |
| ミューテーション非空虚 | **177 / 177 撃墜**（`smoke` 4、`ring` 24〔`video_commit` の 3 を含む〕、`select` 50、`timeline` 99） |
| TCB 公理 | TCB-01〜28（§4）。各行の (a) 依存するハーネス、(b) 公理を固定する自動テスト、(c) 未検証の境界で、下位のハーネスへ 1 対 1 に閉じる |
| Kani 必須集合 | 165 本（`arb-core` 115、`arb-media` 33、`arbd` 10、`arb-os` 5、`arb-adb` 2。`cargo kani list` の実測）。K1・K2・K4・K10・K13・K15・K24・K25 は Verus の核を別のソルバーで確かめる軽量な異種交差（X1）。`pdd-kani.sh arb-core` は 115 / 115 成功（2026-12-03、macOS arm64、Kani 0.68） |
| Kani 拡張集合（`kani-extended`） | 18 本（§3.2）。2026-12-03 に、Verus が任意長で置き換えた 13 本（K2 の 5 本、K4 の 8 本）を退役した |
| 構造ガード | RS-1〜RS-7 違反 0（RS-7 は 8 ファイルを監視、自己試験つき） |

### 1.8 ハーネス軸の実行コマンド

| ハーネス | 道具 | 対象 | 実行コマンド | 実行頻度 |
|---|---|---|---|---|
| Verus | Verus + Z3 | 純粋判定核を任意長・全整数域で演繹証明（層 A の主保証） | `python3 core/scripts/pdd-check.py --verify --mutations` | `verify.sh`（自己試験・静的ゲート）、`.github/workflows/pdd-verus.yml`（検証・ミューテーション・レシート） |
| Kani | Kani（CBMC） | 有界の全入力域。`f64`・バイト列・有限状態表の主保証と、Verus 核への軽量な異種交差 | `cd core && cargo kani -p <crate> -Z stubbing`（必須集合: `arb-core` / `arb-os` / `arb-adb` / `arb-media` / `arbd`）、拡張集合は `--features kani-extended` を追加（`arb-core` / `arb-media` / `arbd`） | `.github/workflows/pdd-kani.yml`（毎週・手動・`workflow_call`・証明ファイルまたは `arb-verified/**` を変更した `develop` への push） |
| Stateright | Stateright | 並行ライフサイクルの全インターリーブ | `cargo test --manifest-path core/Cargo.toml -p arbd --test pdd_stateright_models -- --nocapture` | 毎回の `cargo test`（3 OS） |
| Proptest / Miri | Proptest、Miri | 実 I/O（SQLite・FS・MP4・ワイヤ）と未定義動作 | `cargo test --manifest-path core/Cargo.toml --workspace`、`cargo +nightly miri test -p arb-os --lib shm::`、`PROPTEST_CASES=8 cargo +nightly miri test -p arb-core --lib`、`PROPTEST_CASES=8 cargo +nightly miri test -p arb-media --lib mp4::` | Proptest は毎回、Miri は `pdd-kani.yml` |
| 構造ガード | Konsist、`check-architecture.py` | Kotlin と Rust のアーキテクチャ規則、S2C ラッパ純粋性（RS-7） | `cd ide-plugin && ./gradlew test --tests io.github.shinma06.arb.ArchitectureKonsistTest`、`python3 core/scripts/check-architecture.py`（`--self-test` で RS-7 の自己試験） | 毎回（Gradle テスト、`core/scripts/verify.sh`、CI `test`） |
| TCB 台帳 | この文書の §4 | 形式ハーネスが前提とする外部公理 | — | 変更時にレビュー |

Proptest の試行回数は `PROPTEST_CASES` で上書きできる。重い SQLite / FS 系は既定 24〜64 件に抑えている。

## 2. 検証インベントリ

### 2.1 Kani

ハーネスは二つの集合に分かれる。**必須集合**は `pdd-kani.yml` の `kani` ジョブ（`cargo kani -p <crate> -Z stubbing`）で毎回すべて検証し、失敗・打ち切りはワークフローの失敗になる。必須集合のハーネスは、手元（Kani 0.68 / CBMC 6.11、Apple Silicon）で 1 本 60 秒以内に終わる。CI の Linux ランナーでは実行ごとのばらつきが大きく 60 秒を超えるものもある（§3.1）が、ハーネスごとの打ち切りはなく、ワークフローの制約はジョブのタイムアウト（180 分）だけである。**拡張集合**は手元でこの時間内に検証が終わらなかったハーネス（多くは 5〜15 分で打ち切り、またはメモリ不足）で、現在 18 本が残る（§3.2）。K2・K4 の 13 本は Verus の任意長の証明が置き換えたため 2026-12-03 に削除した。残る拡張集合は §1.6 の規律 1 に従い、層 A の Verus へ順次移し、移し終えた時点で `kani-extended` ジョブごと廃止する。拡張集合は `#[cfg_attr(feature = "kani-extended", kani::proof, ...)]` で通常の `cargo kani` から外し、`--features kani-extended` を付けたときと、結果を記録するだけの `kani-extended` ジョブ（`continue-on-error`、ハーネスごと 15 分打ち切り）でのみ実行する。拡張集合の性質は**形式的には未証明**であり、括弧内の既存テストで確認しているにとどまる。

| ID | 必須集合 | 拡張集合（未証明） | ファイル |
|---|---|---|---|
| K1 | Verus の `arb_verified::select` が全時刻・両窓種の分類、中心規則を含む単調性と端点交換を証明する。Kani の照合は `k1_anchored_matches_oracle_and_swap_invariant`、`k1_bounded_matches_oracle_and_swap_invariant`、`k1_unanchored_always_uncertain`、`k1_anchored_window_expansion_never_demotes`、`k1_bounded_window_expansion_never_demotes`、`k1_frame_range_anchored_by_index_only`、`k1_frame_range_bounded_by_index_only`、`k1_frame_range_unanchored_never_main` | なし | `core/crates/arb-core/src/kani_proofs.rs` |
| K2 | 同じ判定遷移を Verus で任意長の列について証明する。保存と空サイドカートリムの一致、確定を保つ窓での再トリムを含む。Kani の照合は `k2_select_records_equals_trim_with_empty_sidecar_n1`、スライス層 5 本: `k2_slice_select_records_partition_empty_sidecar_n2` / `_n3`、`k2_slice_prior_sidecar_none_main_two`、`k2_slice_prior_sidecar_one_consumes_budget_first`、`k2_slice_prior_sidecar_two_consumes_budget_first`（`partition_with` を固定長配列で検証。組み替えは下記） | なし（出力 `Vec` と `classify_record` まで通す元の形の 5 本 `k2_select_records_equals_trim_with_empty_sidecar_n2` / `_n3`、`k2_prior_sidecar_*` は CBMC が 31 GB でメモリ不足になっていた。`arb_verified::select` が任意長 N で証明し、ミュータント 50/50 撃墜のため 2026-12-03 に退役。分割の性質はスライス層で必須集合に移し、G4 でも確認） | 同上 |
| K3 | Verus の `arb_verified::clock` が、取り込みと履歴の切り詰めが保つ epoch の形、monotonic の写像、logcat 壁時刻の写像を、任意長の triple 列と全 `i64`／`u64` で証明する（[INTENT-007](../pdd/INTENT-007-clock-mapping.md) の C-1〜C-10。順序は発見 F1 の上界 `b1 − hw1 ≤ b2`）。Kani の照合は `k3_pc_sync_probe_boundary_math`、`k3_elapsed_same_boot`、スライス層 13 本（カーネルの `Triple` の固定長配列を本番の抽出関数に通す）: `k3_slice_map_monotonic_one_triple_no_panic_and_boot_tagged`、`k3_slice_map_monotonic_two_triples_no_panic_and_boot_tagged`、`k3_slice_map_monotonic_monotone_on_two_ingest_ordered_triples`、`k3_slice_map_logcat_wall_one_triple_no_panic_and_causal_ceiling`、`k3_slice_map_logcat_wall_two_triples_stable_epoch_causal_ceiling`、`k3_slice_map_logcat_wall_three_triples_stable_epoch_causal_ceiling`（壁時計の飛びなし）、`k3_slice_map_logcat_wall_two_triples_jump_between_read_{before_jump,inside_jump,after_jump}_wall_{forward,rollback}`、`k3_slice_map_logcat_wall_two_triples_jump_between_without_read` | なし（`ClockTimeline` 全体を通す 4 本 `k3_map_device_one_triple_no_panic_and_boot_isolated`、`k3_map_device_two_triples_no_panic_and_boot_isolated`、`k3_map_device_monotonic_monotone_on_two_triples`、`k3_map_logcat_wall_no_panic_and_causal_ceiling` と、3 triple・飛びありの `k3_slice_map_logcat_wall_three_triples_with_jumps_causal_ceiling` は CBMC がメモリ不足になっていた。`arb_verified::clock` が任意長で証明し、ミュータント 133/133 撃墜のため 2026-12-03 に退役。boot の分離は TCB-15 と `time` の単体テスト） | 同上 |
| K4 | Verus は本番と同じ退避・台帳・pin 予算を任意長で検証する。Kani の独立照合は `k4_ring_eviction_plan_realistic_sizes_n1`（1 チャンクでの REQ-04 ピン保護・容量・空き容量下限・各停止判定の正当性。サイズは `u8`、上限は `u16` の範囲）、スライス層 5 本: `k4_slice_plan_n2_unpinned_unpinned` / `_pinned_unpinned` / `_unpinned_pinned` / `_pinned_pinned`（2 チャンク、ピンの組ごと。最古優先の順序と `chunk_id` による同時刻の決着、過剰退避なしを含む。サイズは `u8`、上限は `u16`、空き容量・下限・書き込みは `u64` 全域）、`k4_slice_plan_extreme_u64_n1`（`u64` 全域の 1 チャンクで同じ契約） | なし（元の形の 7 本 `k4_ring_eviction_plan_extreme_u64_n1`〜`_n4`、`k4_ring_eviction_plan_realistic_sizes_n2`〜`_n4` と、スライス層の `k4_slice_plan_extreme_u64_n2` は、CBMC の時間切れ、または CI での時間の余裕不足で必須集合に入れられなかった。`arb_verified::ring` が任意長 N と `u64`/`u128` 全域を証明し、ミュータント 24/24 撃墜のため 2026-12-03 に退役。3 チャンク以上と実リングは G2 で確認） | 同上 |
| K5 | `k5_every_table_edge_is_reachable_by_apply`、`k5_bundle_lifecycle`、`k5_save_job_apply_matches_transition_table_{pinned,draining,materializing,completed,discarded}_pins{0,1,2}`（15 本）、`k5_save_job_apply_matches_transition_table_failed_retryable_path_{empty,blank,real}_pins{0,1,2}`（9 本） | なし | 同上 |
| K6 | `k6_physical_one_pixel_never_jumps_to_bottom_right`、`k6_map_touch_to_frame_bounds_and_domain`、`k6_monotonic_{x,y}_integer_pixels_*`（6 本: 1080→460、2400→1024、1080→1080、1920→1920、3840→1920、2160→1080、整数座標）、`k6_monotonic_x_any_f64_pow2_1024_to_512`、`k6_monotonic_y_any_f64_pow2_2048_to_1024`、`k6_monotonic_x_any_f64_pow2_1_to_1024`（2 の冪寸法、有限 `f64` 全域）（以上 `arb-core`）、`k6_axis_project_range_and_endpoints_span_{0_32767,0_4095,0_1079,0_1080,m1000_1000}`、`k6_axis_project_monotonic_span_{同上}_display_pixels`（`arbd`、軸範囲は固定、値は任意の `i32`） | なし（整数の軸射影 2 本は Verus の `axis` に移管。`arb-core` の `f64` 4 本（`k6_map_touch_to_frame_bounds_and_monotonic`、`k6_monotonic_x_integer_pixels_symbolic_dims_le_4096`、`k6_monotonic_x_any_f64_1080_to_460`、`k6_monotonic_y_any_f64_2400_to_1024`）は 2026-12-03 に退役した。非 2 冪・記号寸法の `f64` 除算は CBMC で終わらず、`f64` は Verus の対象外のため、この範囲の単調性は TCB-29 と Proptest `map_touch_to_frame_is_monotone` に委ねる） | `core/crates/arb-core/src/kani_proofs.rs`、`core/crates/arbd/src/touch_calibration.rs` |
| K7 | Verus の `arb_verified::stride` が、間引きで残す添字（長さ、範囲内で狭義単調増加、両端の保持、`floor(i × (len − 1) / (cap − 1))` の厳密な式）を全 `usize` の `len`・`cap` で証明する（[INTENT-008](../pdd/INTENT-008-touch-decimation.md)）。Kani の照合は `k7_empty_and_single_sample_strokes_are_taps`（`f64::hypot` を任意値スタブで過大近似）、`k7_touch_slop_finite_positive`、`k7_decimate_keeps_endpoints_and_cap_len{2..5}_cap{2..4}`（12 本）、`k7_decimate_passes_through_len3_cap0` / `_cap1`、`k7_decimate_passes_through_single_sample` | なし | `core/crates/arb-core/src/kani_proofs.rs` |
| K8 | `k8_required_buffer_bytes_exact_or_none`、`k8_required_buffer_bytes_rejects_u64_overflow`、`k8_required_buffer_bytes_covers_every_pixel`、`k8_align_up_exact`、`k8_compute_layout_slots_disjoint_and_aligned` | なし | `core/crates/arb-os/src/shm.rs` |
| K9 | `k9_checked_entry_count_bounds_allocation`、`k9_iter_boxes_children_stay_in_parent`、`k9_ticks_to_ns_exact_ts_1`、`k9_avcc_nal_walk_in_bounds_and_nonempty`、`k9_parse_stts_bounded`、`k9_parse_stts_rejects_truncated_header`、`k9_parse_stsc_strictly_increasing`、`k9_parse_stsc_rejects_empty_or_truncated`、`k9_parse_stsz_bounded_by_file`、`k9_parse_stsz_explicit_sizes_fit_box`、`k9_parse_stsz_rejects_truncated_header`（`arb-media/src/kani_proofs.rs`）、`k9_encode_chunk_offset_never_truncates`、`k9_stco_chosen_only_when_every_offset_fits`（`arb-media/src/mux_av.rs`）、`k9_frame_header_accepts_iff_valid_and_roundtrips`、`k9_frame_header_encode_decode_full_u64_len`（`arb-adb/src/wire.rs`） | なし。tick の整数変換は Verus の `ticks`、AVCC 出力寸法は必須 Kani の NAL 走査と TCB-30 | 各ファイル |
| K10 | Verus の `arb_verified::timeline` が任意長・`i64` 全域で、正規化の式と狭義単調性、終端、床検索と包括 OUT、右境界との往復を証明する。Kani の照合は `k10_normalization`（任意の i64 PTS 3 個を正規化し終端用の余地を保存）、`k10_frame_and_trim`（3 枚、各間隔・末尾長 1〜65536 ns、全時刻で床検索・単調性・包括 OUT 逆変換）、`k10_fraction`（1 枚、D が 4 または 7 ns の全整数時刻で端点・単調性・往復。`time_to_fraction`・`fraction_to_time` の `f64` は Verus の対象外で、この有界検査が担う） | 長尺・1 枚・静止とバーストは G3 と JVM の共通ベクトル・仮想時計でも検証 | `arb-verified/src/timeline.rs`、`arb-media/src/timeline.rs`、`arb-media/src/kani_proofs.rs` |
| K11 | `k11_g8_1_api_33_plus_is_never_api_below_min`、`k11_g8_2_unknown_api_is_never_api_below_min`、`k11_g8_4_api_28_to_32_degrades_to_video_and_logs`、`k11_g8_9_disabled_modes_ignore_every_outcome`、`k11_g8_6_fatal_audio_failure_is_sticky_until_restart`、`k11_output_compat_api_floor`、`k11_explicit_source_change_retries_audio`（PDD G8。API は `u32` 全域、モード・音声要求・ラッチ・`scrcpy-server` の音声結果 8 種はすべて記号値。G8-6 は再接続 4 回までの有界な監視モデルで、端末の起動は前進のみ・各回の前に停止→開始が入りうる。期待値はハーネス内の独立オラクルで、本番の `is_fatal` や `label_class` を使わない） | なし | `core/crates/arb-core/src/kani_proofs/k11_audio_policy.rs` |
| K12 | `k12_frame_and_gop_byte_budget_no_overflow_and_bounded`（`u16` 全域の寸法・全 4 画素形式・任意 GOP 長と予算で溢れなし、128 MiB での GOP ストリーミング判定が `len > budget / frame` と厳密一致）、`k12_forward_window_eviction_keeps_cached_bytes_within_budget`（任意 `usize` のフレーム 3 枚・任意の確保可能予算で `cached_bytes == 保持バイト ≤ max_bytes`、窓は連続で復号位置で終わり、返すのは常に `target`）、`k12_sequential_forward_decode_avoids_idr_restart_even_over_128mib`（最大 `u32::MAX` 枚の GOP で、冷えたシークは IDR から 1 回だけ、保持 3 枚までの任意の窓から `+1` 要求は再起動なしで 1 枚だけ復号。帰納法で `k` 歩は `k` 回の復号）、`k12_backward_or_cross_gop_seek_restarts_from_target_idr_and_bounds`（逆方向・別 GOP・別形式は対象 GOP の IDR から `IDR..=target` だけ復号、窓内の逆方向は復号 0）、`k12_filmstrip_cache_rejects_mismatched_content_digest`（`ARBFS002` でファイル長・フレーム数・SHA-256 指紋の 3 つが一致したときだけ受理、指紋だけの不一致と旧 `ARBFS001` は拒否） | なし | `core/crates/arb-media/src/playback.rs`、`core/crates/arb-media/src/kani_proofs.rs` |
| K13 | Verus の `arb_verified::timeline` が任意長・`u64` 全域で、トリムの成功条件（必要十分）、各尺が交差長で正、総尺が OUT − IN、全相対時刻での表示フレーム同値、量子化の成功条件（必要十分）・累積境界の式・総 tick・半 tick の誤差上限、トリム後の timescale の引き上げ（最小で 1 GHz 以下）を証明する。Kani の照合は実時間トリムの範囲と正長、ns 総尺保存、任意の相対時刻での表示フレーム同値、不正範囲の拒否、ティックの正長と総和 | VFR 3 枚の各間隔 1〜65536 ns と全有効区間。量子化は各 1〜256 ns の 3 枚、8 ns/tick で丸め・予約・表現不能の各分岐を検証する。MP4 の復号結果と timescale 切替は G3 とバーコード試験で検査する | `arb-verified/src/timeline.rs`、`arb-media/src/timeline.rs`、`arb-media/src/kani_proofs.rs` |
| K14 | `k14_carry_in_none_without_coverage`（同じキーの 1 本の被覆区間が `[f_prev, W0]` を含まなければ必ず `None`、含めば必ず `f_prev` を選ぶ）、`k14_carry_in_selects_latest_valid_pre_window_frame`（選ぶのは `W0` より前で位置・時刻とも最も遅いフレームだけで、後続に窓前フレームがない）、`k14_carry_in_rejects_boot_session_or_dims_mismatch`（boot・セッション・寸法のキーが一致する被覆区間なしでは選ばず、最遅フレームが不一致なら古い一致フレームに戻らない）、`k14_coverage_duration_bounded_and_monotone`（`0 ≤ 被覆 ≤ 窓長`、区間の追加で減らない、1 区間は切り取り長に一致、窓全体を覆えば窓長）、`k14_ledger_beacon_extends_only_within_gap`（ビーコンだけでは開かず、途絶前のビーコンだけが区間を延ばし、遅れたビーコンは閉じる） | フレーム 3 枚（時刻は `i16` 全域、受信順で非減少）・被覆区間 2 本・キー 3 種・`W0` と窓端は `i16` 全域、途絶判定の幅は `u8` 全域。本番の `select_carry_in`・`coverage_duration_in_window`・`StreamCoverage` を直接実行する。保存経路の時刻軸の対応、MP4 の書き出し、端末のビーコン・切断の意味は保存の端から端までの試験（`capture_coverage_tests.rs`）と G3 で確認する | `arb-core/src/coverage.rs`、`arb-core/src/kani_proofs/k14_coverage.rs` |
| K15 | Verus は任意長の先頭復号性と u64 全域の宣言・ファイル・行数の整合を検証する。Kani の独立照合は `k15_decodable_start_is_the_first_decodable_frame`（参照のある先頭は 0、それ以外は最初のキーフレームを選び、それより前は孤立フレームだけ。復号できるフレームがなければ `None`）、`k15_saved_track_always_passes_the_commit_check`（書けなかった映像・0 枚は `absent`、先頭を落とせば `partial`、落とさなければ `present`。結果は必ず確定前検査を通る）、`k15_commit_check_matches_the_oracle`（`video.mp4` のない映像宣言、0 枚の宣言、行数の不一致、宣言のない映像ファイル・行をすべて拒否） | キーフレーム列は長さ 0〜4 の任意値、枚数・行数・バイト数は `u8` 全域、状態は 4 種と宣言なし。本番の `decodable_start`・`saved_video_track`・`check_video_commit` を直接実行する。H.264 の実際の復号可否・MP4 化・バンドル確定前の検査は保存の端から端までの試験（`capture_coverage_tests.rs` の W3B 再現 A・B）とストレージ試験で確認する | `arb-core/src/video_commit.rs`、`arb-core/src/kani_proofs/k15_video_commit.rs` |
| K17 | 任意 UID による偽装拒否、入力の i32 座標境界と K6 の写像 | 1024 × 2048 の表示から 512 × 1024 の映像に写す。任意の座標・UID で 2 本成功、4 つの cover が到達 | arb-core の kani_proofs.rs と injected_input.rs |
| K20 | クラッシュ前後の合計窓が 600 秒以内、直前区間が最小値以上、P = 0 で D を維持 | 設定が受理する全域 | `arb-core::config::crash_pre_roll_secs` |
| K18 | `k18_stack_top_keeps_the_first_app_frame_within_the_cap`（クラッシュの `stack_top` は先頭 10 フレームを落とさず、最初のアプリ行 `first_app_frame` を必ず含み、11 行以下。アプリ行がないと報告するのは本当にないときだけ） | フレーム列は長さ 0〜13 の任意の真偽値（アプリ行か否か）。文字列の抽出は表 `crash-detail-table.json` と G9 の proptest で検査する | `core/crates/arb-core/src/kani_proofs/k18_crash_stack.rs`、`core/crates/arb-core/src/analytics/crash_detail.rs` |
| K19 | `k19_contact_sheet_partitions_range_and_keeps_anchors` は両端、予算内の重要フレーム、厳密昇順、採用数の上限、除外集合との排反・完全被覆を検査する | 開始位置とアンカー 3 個は `usize` 全域、範囲長 1〜17、予算は 2 以上。実装と同じ選択処理が各出力へ渡す番号を検査する。重要フレームを残して間引く場合と、重要フレームが予算を超える場合に cover を置く。公開関数の 2 つの戻り値も `k19_public_selection_returns_both_buckets` で照合する。範囲と描画の対応は直接 RPC・全交渉版の stdio 試験で検査する | `arb-media/src/contact_sheet.rs`、`arb-media/src/kani_proofs.rs` |
| K21 | `k21_tap_crop_rect_bounds_and_contains_tap`（公開既定値 `TapCropOptions::default()` の `tap_crop_rect` は、幅・高さが正の `u32` 全域の映像と画像内の任意のタップで必ず矩形を返し、幅・高さは正、矩形は画像内、タップを含み、`tap_rel` は矩形内）、`k21_place_crop_stays_in_frame_and_contains_tap`（配置関数 `place_crop` は `u32` 全域の画像長と 1〜画像長の任意の切り出し長で同じ性質を持ち、両側に余地があれば中央に置く）、`k21_tap_crop_rect_rejects_taps_outside_the_frame`（画像外のタップと 0 寸法は `None`） | 切り出し長は本番の `crop_extent`（`f32` の比率と `f64` の丸め）をそのまま通す。描画（`render_tap_crop_png`）はこの関数の矩形を切り出し、メタデータ経路（`metadata_only`）は同じ関数を呼ぶので、両経路の一致は構造上成り立つ。PNG の符号化と画素の複写は G3 と `contact_sheet.rs` の試験で確認する | `arb-media/src/contact_sheet.rs`、`arb-media/src/kani_proofs.rs` |
| K22 | `k22_device_clock_offset_no_overflow_and_nonneg_uncertainty` は同期プローブ・triple・ホスト時計の 7 個の `i64` 全域で、端末壁時計とホスト壁時計の差、往復時間からの誤差と `i128` 中間計算を検証。`k22_trigger_parts_no_overflow` は旧バンドルのトリガー近似を検証。`k22_finish_estimate_preserves_sign_and_nonnegative_uncertainty` は両経路共通の本番の丸め、誤差の加算、範囲外の処理を全入力で実行し、ずれの符号と不確かさの非負性を検証 | 算術スタブなし。ドリフト 200 ppm・読み取りずれ 1 ms・旧バンドルの 1 秒は物理的な前提（TCB-24）。プローブ選択と公開値は単体・保存・実 stdio の試験で確認する | `arb-core/src/time.rs`、`arb-core/src/kani_proofs/k22_clock_offset.rs` |
| K23 | `k23_fit_within_bounds_without_overflow`（`arb_inspect_frames` の JPEG タイル寸法 `fit_within` は、正の `u32` 全域の幅・高さと正の `u32` 全域の箱の辺で、幅・高さとも 1 以上・箱の辺以下、収まる画像は寸法不変、収まらない画像は長辺がちょうど箱の辺。溢れ・0 除算なし。cover 4 件） | なし。Verus の `tile` が全 u32 入力の最近接比率を証明し、`fit_within_keeps_the_aspect_ratio` が本番の入口を標本検査する | `arb-media/src/jpeg.rs`、`arb-media/src/kani_proofs.rs` |
| K24 | Verus が本番の保存窓・アンカーを全入力で証明する。Kani 2 本は公開 API を通して独立に照合する。保存窓の終端・開始・経過時間を `i64`／`u64` 全域で検証。録画中の終端はホスト時刻に対し単調。停止後は保持終端をホスト時刻以下に制限し、未来でない最新イベントを閉区間に含める。経過時間は `i64::MAX` ns で飽和する。保持データのない停止状態では窓を生成しない | なし | `core/crates/arb-core/src/kani_proofs/k24_save_window_anchor.rs` |
| K25 | Verus の `arb_verified::timeline` が任意長の境界列と `u64` 全域の終端で、境界列が 0 で始まり OUT で終わること、各デルタが `1..=i32::MAX`、全ての開始時刻の通過、デルタの総和が OUT、上限件数での拒否（必要十分）、焼き込み元の絵の床検索を証明する。Kani の照合は任意の u64 の終端まで VFR 静止サンプルを正の i32 範囲のデルタに分割。各ステップで厳密に前進し、消費尺と残り尺の和は一定、最終ステップは終端と一致する | 任意の u64 に対する帰納ステップと、本番の境界列生成 `overlay_schedule`（映像・操作境界、終端は 8 秒まで）を検証する。エンコードと書き出しは実 MP4 の stts・末尾の画像で検査 | `arb-verified/src/timeline.rs`、`arb-media/src/timeline.rs`、`arb-media/src/kani_proofs.rs` |

K3〜K9 の一部は、完了しなかった元の形を次のように組み替えて必須集合に入れている。組み替えで定義域を狭めた分は、各項目に明記した範囲だけが機械検証済みである。

- K8: 二つの 64 ビット乗算器の同値性と `y * stride` の非線形境界を一度に解かせる形は 13 分経っても終わらなかった。`exact_or_none`（高さ 2^16 以下で `len == stride * rows`）、`rejects_u64_overflow`（溢れる唯一の形）、`covers_every_pixel`（全 `u32` 域での `row < rows` と `col < stride` の線形な事実）に分け、三つを合わせて 8K を含む高さ 2^16 以下の全フレームで元の性質を導く。高さ 2^16〜2^31 の厳密値は機械検証していない。
- K9 のパーサ: エラー文の `format!` が記号整数を十進文字列にする処理（64 ビット除算のループ）で CBMC が止まるため、`#[kani::stub(std::fmt::format, ...)]` で文字列生成だけを空文字に置き換える。`Ok`/`Err` の判定と境界検査はすべて本番コードのまま検証する。
- K9 の表パーサ（`parse_stts` / `parse_stsc` / `parse_stsz`）: 記号長スライスをやめ、固定長配列（stts 24 バイト、stsc 32 バイト、stsz は定数サイズ分岐 12 バイト・明示サイズ分岐 20 バイト）にした。エントリ数と各フィールドは記号値で、0〜2 エントリと末尾の余りバイトを含む。短すぎる入力の拒否は別ハーネス（7 / 11 バイト、stsc は 7・11・15 バイト）で検証する。長さによる受理条件は `checked_entry_count`（24 バイト以下の全長さ）で別に証明済み。各ハーネスの `kani::cover!` で `Ok` 経路が到達可能（SATISFIED）であることも確かめている。パーサの戻り値は `ManuallyDrop` で保持し、`MediaError` 内の `io::Error` の drop glue だけを解かせない（TCB-14）。
- K9 `ticks_to_ns`: `ts = 1` のオラクルを除算から乗算だけの商余り関係（符号なしは `q·ts ≤ n < (q+1)·ts`、符号付きは 0 方向切り捨て版、飽和は `n ≥ MAX·ts` / `n ≤ MIN·ts`）に置き換えた。積はすべて 2^127 未満なので `wrapping_*` は正確である。`ts = 90000` / `u32::MAX` と単調性 3 本は、本番側の 128 ビット除算器がボトルネックのまま（ソルバーを CaDiCaL / Kissat / MiniSat / Z3 に替えても、ticks を 24 ビットに制限しても 10 分で終わらない）。
- K3: `ClockTimeline` は `ingest_device_triple` を通さないと作れず、`BTreeMap<String, BootEpochState>`・`String`・`Vec<DiscontinuityEvent>` の展開で triple 1 本でも CBMC がメモリ不足になる。そこで `time.rs` から、`epochs.get(boot_id)` で boot epoch を選んだ後の本体を `map_monotonic_in_epoch` / `map_logcat_wall_in_epoch`（`pub(crate)`）として抽出し（挙動不変のリファクタ。`epoch.triples` → `triples`、`self.config` → `config`、`epoch.wall_jump_indices` → `wall_jump_indices` の置き換えのみ）、固定長の triple 配列（1〜3 本）と記号的な設定値で直接検証する。単調性と飛びあり経路は ingest の不変条件（同じ epoch 内で `monotonic_ns` と `boottime_ns` が非減少）を前提にし、`wall_jump_indices` は ingest が記録しうる全添字集合の上位集合を与える。飛びありの 2 triple は、読み取り時刻の位置（飛びの前・中・後・読み取りなし）× 壁時計オフセットの向き（前進・巻き戻し）で入力を分割した（求解時間のためだけの分割で、合わせて全入力を被覆する）。抽出関数は現在 `arb_verified::clock` の `map_monotonic` / `map_logcat_wall` を呼び、結果を `TimeAlignment` に写すだけである。`ClockTimeline` 全体を通す元の 4 本と、3 triple・飛びありの 1 本は、同じ性質を Verus が任意長で証明したため 2026-12-03 に削除した（INTENT-007）。2 triple の単調性ハーネスが見ている順序 `b1 ≤ b2` は、3 個以上では成り立たない（発見 F1）。任意長で成り立つのは `b1 − hw1 ≤ b2` で、こちらを証明した。boot epoch の選択だけが公理に残る（TCB-15）。
- K4: チャンク ID を 1 バイト（`"a".."d"`）にし、オラクル側で記号長 `Vec` を再ソートせず、出力の順序を直接検査する。必須集合に入れたのは、現実的なサイズ（チャンクのバイト数と時間は `u8`、上限は `u16`）での 1 チャンクの安全性（REQ-04 ピン保護、容量、空き容量の下限、各停止判定の正当性）だけ。同じ性質を `u64` 全域で見る `extreme_u64_n1` は手元 24 秒だが CI の Linux で 68 秒かかり、分割や SAT ソルバーの切り替えでも 1 本 17 秒（手元）を切れなかったため拡張集合に置いていた。最古優先の順序は 2 チャンク以上でのみ意味を持ち、n = 2 の安全性だけでも 150 秒で打ち切っていた。これら 8 本の拡張集合は、`arb_verified::ring` が任意長・`u64`/`u128` 全域で同じ契約を証明したため 2026-12-03 に削除した。`alloc::slice::stable_sort` は挿入ソートでスタブ化する（TCB-13）。2 チャンクの順序は後述のスライス層で必須集合に入れた。
- K5: 6 状態 × 7 イベントの直積を一度に解かせる形は CBMC が 31 GB でメモリ不足になった。開始状態とピン数（0〜2）ごとに分け、`Retarget` を受理する唯一の状態 `FailedRetryable` はさらに再ターゲット先（空・空白・実パス）ごとに分ける。イベントは記号値 `k % 7` のまま 7 種すべてを検証し、各性質は含意形（`!ok || …`）で全経路の表明に到達させる。24 本を合わせると、ピン 2 個以下・パス 3 種での元の性質になる。
- K6 `map_touch_to_frame`: 境界側（Some になる条件と出力範囲）は記号的な寸法（2^14 以下、0 を含む）・全 4 形の表示ジオメトリ・NaN と ±∞ を含む任意の `f64` 座標で検証する。単調性は軸ごとに分け（他方の軸は `1 → 1` の `0.0` に固定）、非 2 冪の具体寸法 6 組では整数座標、2 の冪寸法 3 組では有限 `f64` 全域で検証する。非 2 冪の定数による記号 `f64` 除算は 10 分で終わらず、記号的な寸法も 5 分で終わらない。この形の 4 本は拡張集合に置いていたが、2026-12-03 に削除した。非 2 冪・記号寸法での `f64` 単調性は、IEEE 754 の丸めの単調性（TCB-29）と Proptest `map_touch_to_frame_is_monotone`（寸法 `1..=16384`、両軸、有限の座標）に委ねる。`1 → 1` 寸法は `min(frame - 1)` で出力が常に 0 になり単調性の検査にならないため、必須集合に入れない。
- K6 `Axis::project`（`arbd`）: 記号的な `(min, max)` では除数が記号になり 128 ビット × 128 ビットの乗算器が残る。実在するタッチ軸の範囲 5 種（`0..=32767`、`0..=4095`、`0..=1079`、`0..=1080`、`-1000..=1000`）に固定し、値は任意の `i32` で検証する。範囲・端点は画素数 `1..=2^13` の記号値、単調性は画素数 720/1080/1440/2400/3120/4096 のいずれかで `v` と `v + 1` を比べる（全組は帰納法で従う）。`0..=1080` と `0..=1079` は `min == 0` のドライバ特例（`max == pixels` / `max == pixels - 1`）を通る。
- K7 `decimate`: `len` と `cap` が両方記号だと `u128` の歩幅除算で CBMC がメモリ不足になる。具体的な `(len, cap)` ごとに分け、元の記号的定義域 `len ∈ 1..=5`、`cap ∈ 2..=4` を全て被覆する（`len = 1` は `cap` 記号の単一サンプル版）。性質も強化した（出力長、各出力が無改変の入力で添字が厳密増加、先頭と末尾を保持、座標は任意の `f64`）。元の記号版は削除した。添字の式そのものは `arb_verified::stride` が全 `usize` で証明し（INTENT-008）、`decimate` は返った添字で標本を写すだけである。
- K2 スライス層では固定長配列の記号入力を本番の `partition_with` に渡し、出力の順序、隔離の先着順、各件数を独立した参照実装と照合する。本番は先に既存サイドカーを渡し、各行に `Pass::advance`、最後に `Pass::finish` を使う。Verus の `partition` は同じ遷移を任意長で検証する。Kani の n1 は文字列と公開 API を含む。
- K4 スライス層: `RingEvictionPlanner::plan` の本体を `plan_refs`（`pub(crate)`、`&mut [&RingChunkMeta]` を受け取り、退避数と停止理由だけを返す）として抽出した。退避可能チャンクの抽出は `filter().collect()` から同じ順序を保つその場の前詰めに変わり、`plan` は参照を `Vec` に集めて先頭 `evict_count` 件の ID を複製するだけになった（判定順序、`u128` の合計、`(created_cont_ns, chunk_id)` の安定ソート、`pinned_bytes`、各停止理由の値は不変）。ハーネスは固定長のチャンク配列と参照配列を渡すため、`Vec<&RingChunkMeta>` も ID の `String` 複製も展開しない。2 チャンクはピンの組 4 通りに分け（`pinned_pinned` では退避可能なチャンクがないため、退避ループ内の表明は構造上到達せず、代わりに「何も退避しない」を表明する）、`u64` 全域は 1 チャンクを必須とする。2 チャンクの `u64` 全域と 3 チャンク以上は Verus が任意長で証明する。
- K12 `playback.rs`: `GopLruCache::fetch_forward` の窓操作を `reuses_forward_window`（窓を再利用できるか）と `advance_forward_window`（`next..=target` を順に復号し、古いフレームを捨てて予算内に保つ）、`fetch_frame` の全 GOP 判定を `full_gop_exceeds_budget`、`FilmstripCache::load_from_file` の検査を `from_bytes` として抽出した（挙動不変のリファクタ。窓は `FrameWindow` トレイトを通し、本番は `VecDeque<DecodedFrame>` そのもの。`frame.byte_len()` → `bytes()`、`frame.frame_index` → `index()` の置き換えのみ）。ハーネスは固定長配列の FIFO モデル `Window` と、`fetch_forward` の再利用・IDR 再起動の分岐を写した `ForwardModel` を使う（TCB-20）。逐次復号は「冷えたシーク」と「保持 3 枚までの任意の窓からの `+1` 歩」の基底・帰納段に分け、GOP 長は `u32::MAX` まで、フレームサイズと予算は記号値のまま検証する。予算は `1..=isize::MAX`（Rust の確保上限）に限る。`usize::MAX` では飽和した比較が発火せず計数が溢れうるが、本番の予算は 128 MiB 定数である。`filmstrip.bin` はエントリ 0 件・正しいチェックサムの 68 バイトに固定し、期待側のファイル長・フレーム数・指紋 32 バイトを記号値にする（エントリ解析部は到達しない）。

### 2.2 Stateright

| ID | モデル | 検査する性質 |
|---|---|---|
| S1 | IDE JVM 2 台・daemon・tray・CLI 常駐 daemon・単一インスタンスロック | ロック所有者は高々 1、保存中・クラッシュ処理中の強制停止なし、所有者以外は許可済みハンドオーバーなしに停止できない、全親の死亡と EOF 後に親結合子が残らない、ウィンドウ 1 枚を閉じても子は生存、tray 無効化で daemon は止まらない、CLI 常駐 daemon は CLI 終了後も生存。収束: 全親死亡後に子とロックが解放される／生存 IDE の supervisor が tray を再取得し、手動終了は自動復活しない |
| S2 | REQ-04 二相保存・単一ライタ・ディスク圧迫・クラッシュ／再起動／アップグレード・ゴミ箱 24h 猶予・リース・GC | `data_dir` ライタは高々 1、非終端ジョブが pin したチャンクは退避されない、Phase-1 後は `Committed` か回復可能、物理削除は管理下・非レガシー・`Trashed`・24h 経過・リース 0・ジョブ 0 のときのみ、レガシー schema 3/4 と非 ARB `.staging-*` は不変、クラッシュ回復後に ARB 所有 staging が残らない、再起動後の保存窓は新しい boot を選ぶ。到達性: ディスク回復後 `FailedRetryable` は `Completed` に到達できる |
| S2 GC | GC の公開パス置換・二段階 claim（`.purging-` → `.purged-`）・再検証・クラッシュ再開 | 外来実体は決して物理削除されない、照合失敗時は `Trashed` に戻り公開パスが空なら返却する。到達性: 事前照合と claim の間の置換が最終照合で止まる／元実体が削除されても公開パスの置換物は残る |
| S3 | 世代 0..=2・キャプチャ・ストレージ圧迫・シャットダウン・映像／音声（API 28–32 と 33+）・制御・古いワーカ・保存ドレイン水位・ロック順序 | 古い世代のイベントは現世代を変更しない、遅れた水位があるのにドレイン完了を報告しない（タイムアウト／ギャップ記録を除く）、`handover_gate` → `capture` のロック順序を逆転しない、ユーザーの再有効化を `AutoAttachTick` が消さない、`shutting_down` は `capture_enabled` を永続化しない、映像のみの EOF は再接続／ギャップに遷移する |
| S3 attach | 遅延アタッチ（`(serial, generation)` トークン）・端末切替・ストレージ圧迫・再有効化 | 選択中の端末・現世代のみ稼働する、再有効化状態は遅延アタッチ完了後も保持される。再起動後も明示した端末と録画意図の組を引き継ぐ（[S3 attach](../../core/crates/arbd/tests/pdd_stateright_capture_s3.rs)）。到達性: 別端末の古いアタッチが棄却される／圧迫回復後に再開できる |
| S4 | 2 接続 × 2 世代のビューポート開閉・書き出し完了・接続 EOF・ハンドオーバー | ビューポートまたは書き出し稼働中のハンドオーバーは拒否される、EOF と完了のドレインで必ずアイドルに収束する、1 要求あたりの公開は高々 1 回。到達性: EOF 後も書き出しが生存する／両世代で両クライアントが公開できる |
| S5 | クラッシュ自動保存の検出・params 書込み・pin・post-roll の期限／切断・終了・再起動リプレイ（TCB-16） | 同一 boot 内の同一クラッシュ確定は高々 1 回、永続 pin は再起動後に必ずリプレイされる。到達性: 別 boot の同一署名は 2 回保存される |
| S6 | Studio の再生時計、seek 世代、共有 RPC の再接続、編集タブが所有する viewport と SHM reader | 遅延応答が意図時刻と新しい再生を保つ。同一フレームの保持中に seek を追加しない。失敗時は有限回で理由を表示して停止し、再生再開時はループが起床する。再取得と破棄が競合しても資源を解放する。 |

S6 は `cargo test --manifest-path core/Cargo.toml -p arbd --test pdd_stateright_playback_s6 -- --nocapture` で再現できる。PTS を 0・3 ns、終端を 4 ns とした 2 枚の VFR 映像について、通常再生 5,157 状態、ループ 5,157 状態、単一フレーム区間ループ 4,334 状態を探索した（Apple Silicon の debug ビルドで合計 0.12 秒）。世代は実行中の要求が現行か旧世代かで区別する。`seekLock` の待ち行列では、世代照合を通れる最新の要求を保持する。復旧と解放の収束は RPC が返り、待機スレッドが実行されることを前提とする。SHM 所有数はセッションが保持する reader と開いたファイルチャネルを数える。JVM が `MappedByteBuffer` の OS マッピングを回収する時刻は検証範囲外。

[共有トレース](../specs/playback-s6-traces.json) の16本では、同じ操作と障害の順序から Stateright が発行する seek 列を再構成し、最終状態を Kotlin と照合する。`PddS6PlaybackTraceReplayTest` は本番の再生・表示状態、接続サービス、viewport セッションと SHM reader を実行する。時計と daemon 側の応答・接続 EOF はテストで制御する。3個の変異（到着フレーム時刻の書き戻し、古い失敗の受理、再取得中の解放漏れ）に対して反例を確認する。

### 2.3 Proptest / Miri

| ID | 対象 | ファイル |
|---|---|---|
| G1 | 実 SQLite/WAL `Catalog`（2 接続、1–32 操作列）と独立参照モデル、暦日・オフセット厳格拒否、ゴミ箱 24h 猶予 | `core/crates/arb-storage/tests/pdd_g1_catalog_props.rs` |
| G2 | 実 `RingStore` + 偽ディスク + 再起動でリセットする偽時計 + 各境界での障害注入 → 再オープン → retry/retarget、pin チャンク SHA-256 不変、レガシー schema 3/4 フィクスチャ不変 | `core/crates/arb-storage/tests/pdd_g2_ring_crash_props.rs` |
| G3 | 破損 MP4・深い入れ子・巨大テーブルで panic/OOM/スタック溢れなし、可変 GOP / VFR の mux → open → trim → share 往復（`edts`/`elst` なし、faststart）、30 秒の静止保持（最終サンプル長を明示した 1〜3 枚の MP4）の生成 → 再オープン → 保持区間内の任意のサブフレーム実時間トリム（`elst=0`、保持中の画を維持） | `core/crates/arb-media/tests/pdd_g3_media_props.rs` |
| G4 | 複数ストリーム（ログ・音声・タップ・巨大ストローク・部分重複・別 boot）の保存 → 全範囲トリム保存則と非アンカー予算 | `core/crates/arbd/tests/pdd_g4_multistream_props.rs` |
| G5 | `SaveJobMaterializeParams` の過去 JSON 互換（全追加フィールドの `#[serde(default)]` 検査）、リングチャンクの符号化往復と任意バイト非 panic | `core/crates/arbd/src/capture_pdd_g5_tests.rs`、`core/crates/arbd/tests/fixtures/pdd_g5_params_v2_minimal.json` |
| G6 | wire / scrcpy ストリームの任意分割と `Interrupted`/`TimedOut`/EOF 注入（連続解析と一致、完全レコード接頭辞 + 明示ギャップ） | `core/crates/arb-adb/tests/pdd_g6_stream_fault_props.rs` |
| G7 | SHM 奇数幅・全 4 形式・stride/padding の Rust/Kotlin パリティ（共通ゴールデン表 48 行）と短いプレーンの拒否 | `core/crates/arb-os/tests/pdd_g7_shm_parity_props.rs`、`ide-plugin/client-core/src/test/kotlin/io/github/shinma06/arb/shm/ShmLayoutParityTest.kt` |
| G8 | 音声ポリシー（Android 13 の「音声キャプチャ非対応」誤表示の再発防止）。G8-3: `build_server_args` は API 33〜`u32::MAX` で `audio=true audio_source=playback audio_dup=true`。明示選択の互換方式では API 30 以上で `audio_source=output` を渡し、`audio_dup` を省く。各方式の既知の下限未満と無効時は `audio=false`。G8-5: API 33 以上・不明での失敗結果は実行時の原因へ単射に対応し、`scrcpy-server` 標準エラーの末尾が `audio_reason` に入る（純関数と、`codec_id = 0 / 1`・即切断を返す模擬ソケットでの `arbd` 音声リーダー）。G8-6: 致命的な失敗の後は同じ `(serial, boot_id)` が `audio=false` に固定される。G8-7: Kotlin の網羅表（全 `AudioCause` × 状態 × API で「非対応」の表示 ⟺ `api_below_min`）。G8-8: 共有正本表 `docs/specs/audio-policy-table.json`（2 方式、86 行）を Rust と Kotlin の両方が読み、状態・原因・表示区分の一致を検査 | `core/crates/arb-core/src/audio_policy/tests.rs`、`core/crates/arb-adb/tests/pdd_g8_audio_args_props.rs`、`core/crates/arbd/src/live_adb.rs`（`g8_*`）、`core/crates/arbd/src/capture.rs`（`g8_*`）、`ide-plugin/client-core/src/test/kotlin/io/github/shinma06/arb/state/AudioPolicyTableTest.kt` |
| G9 | #589・#584: 任意のログ列でクラッシュ詳細の抽出が panic せず、`stack_top` の各行は対象 PID・同じ boot・`AndroidRuntime` の行から取り、`first_app_frame` は `stack_top` に含まれる。アプリ UID（10000〜19999）のログはどのシステムタグでもプロセス終了を作らず、各イベントの元行は信頼 UID。`package` の有無で `crashes`・`process_events`・`screens`・`taps`・`app_logs` の件数・順序・内容（注釈を除く）は変わらず、`package_not_seen` はどの行にも現れないときだけ出る | `core/crates/arb-core/tests/crash_detail.rs`、`core/crates/arbd/src/inspect_export/overview_rows.rs` |
| M1 | ヒープ上の整列 `RingView`：長さ 0,1,7,8,9,15,16,17、末尾境界、1 ライタ + 2 リーダの多世代並行 | `core/crates/arb-os/src/shm.rs`（`m1_*`） |
| M2 | `arb-core` 全 lib テスト、`arb-media::mp4` の純粋パーサ（`miri_pure_tests`） | `core/crates/arb-core/src/`、`core/crates/arb-media/src/mp4.rs` |

Miri の隔離環境ではファイルシステムと mmap を使えないため、既存の FS/mmap テストは `cfg_attr(miri, ignore = ...)` で Miri 実行時のみ除外している（通常の `cargo test` では全 OS で実行する）。

### 2.4 構造ガード

| ID | 規則 | 実装 |
|---|---|---|
| KON-1 | `..arb.ui..` は Files 書き込み・`FileOutputStream`・`FileWriter`・`ProcessBuilder`・`Runtime`・SQLite を直接使わない | `ide-plugin/src/test/kotlin/io/github/shinma06/arb/ArchitectureKonsistTest.kt` |
| KON-2 | 具象アクションは `ActionUpdateThread.BGT`、`*Content.kt` と `update` は RPC・プロセス・ブロッキング待ちを参照しない、子プロセス所有は `ArbdDaemonService`（アプリケーションレベル）と `ArbdProcessManager` のみ | 同上 |
| KON-3 | Swing ウィジェット（`JButton` など）と Swing UI DSL を本番コードで使わない | 同上 |
| KON-4 | OS 検出は `HostOs.kt` のみ、`HostOs.*` 分岐は `HostOs`/`ArbPaths`/`LocalIpcTransport`/`Win32NamedPipes` のみ | 同上 |
| KON-5 | `client-core` は IntelliJ/Jewel/Compose/Swing を import しない。プラグインと client-core の本番・テストコードで、旧設定移行器・旧設定ストアを参照するファイルは 0 件 | 同上 |
| KON-6 | 音声の「非対応」表示（`音声キャプチャ非対応` / `音声: 非対応`）を書けるのは `AudioPolicyTable` だけ。`AudioPolicyTable.classOf` は `else` のない網羅 `when`（PDD G8-7） | 同上 |
| RS-1 | `arb-core` の通常依存 ⊆ {arb-verified, serde, serde_json, thiserror}、`arb-verified` の通常依存 ⊆ {vstd}（`arb-cli`/`arb-tray` などの上位から参照しない）、`arb-cli`/`arb-tray` はエンジン crate に依存しない、`arb-storage`/`arb-media`/`arb-adb` 間の横依存なし、`arb-core`・`arb-verified` の本番コードに FS・ネット・プロセス・スレッド・時計・OS cfg なし | `core/scripts/check-architecture.py` |
| RS-2 | OS `cfg` は `arb-os`、`arb-media/src/codec/`、`arb-tray/src/native_tray.rs` のみ | 同上 |
| RS-3 | `forbid(unsafe_code)`: `arb-core`/`arb-verified`/`arb-storage`/`arb-adb`/`arb-cli`/`arbd`。`deny(unsafe_code)`: `arb-media`/`arb-tray`（許可は `videotoolbox_backend.rs` と `native_tray.rs` のみ） | 同上 |
| RS-4 | 本番コードの直接 `fs::rename` は `arb-os/src/fs.rs` のみ | 同上 |
| RS-5 | ライブラリ 6 crate（`arb-verified` を含む）の非テストコードで `unwrap`/`expect` を clippy で禁止、`arbd` の全 RPC が GUI（`ArbdRpcClient`）/CLI/MCP から呼ばれ、クライアントが未実装 RPC を呼ばない。`bundle.gc`・`bundle.forget` は GUI と CLI に必須で、人間が管理する共有状態を変える RPC（録画の開始・停止、設定更新、退避・復元・GC・forget、保存ジョブの操作）は MCP の実装に現れない | 同上 |
| RS-6 | 欠落した実体は型付きの `DaemonError::NotFound` で分類し、メッセージ文字列では判別しない（`arbd` を含む本番コードで `DaemonError::NotFound(` の直接構築を禁止） | 同上 |
| RS-7 | **S2C ラッパ純粋性（X1 シーム）**。判定・集計を `arb-verified` へ委譲した 8 つの本番ラッパが、非テストコードで検証済みカーネルの関数を実際に呼び（import・再エクスポート・型参照・コメント・文字列だけでは足りない）、委譲済みの算術を手書きで再実装しない（改行を挟んだ式も検出する）。`arb-storage/src/ring.rs` は `arb_verified::ring` を呼び、`saturating_add(u128::from` / `saturating_sub(u128::from` / `host_free_bytes.saturating_sub(` を含まない。`arb-core/src/state.rs` は `arb_verified::ring` を呼び、`host_free_bytes.saturating_sub(` を含まない。`arbd/src/capture.rs` は `arb_verified::ring`（pin 予算）、`arb-core/src/selection.rs`・`save_window.rs`・`arbd/src/trim_range.rs` は `arb_verified::select`、`arb-core/src/video_commit.rs` は `arb_verified::video_commit`、`arb-media/src/timeline.rs` は `arb_verified::timeline` を呼ぶ。`#[cfg(test)]`・コメント・文字列（複数行の raw string を含む）は対象外。検査はファイル単位で、1 ファイルが複数の操作を委譲する場合に個々の呼び出しの消失は RS-7 だけでは検出しない（操作ごとの委譲は X1 の Kani・Proptest が実ラッパ経由で照合する）。`python3 core/scripts/check-architecture.py --self-test` が全ラッパの欠落・再実装・テスト内の誤検出なしを合成ソースで、実ラッパへの回帰注入で確かめる | 同上 |

### 2.5 Verus カーネル（層 A の主保証、PDD Kit）

Kani の有界証明では届かない純粋カーネルを、`core/crates/arb-verified` で Verus により無制限の入力長・全整数域で証明する。ここは §1.1 の層 A で、AL-4 の主保証である。依存は `vstd` だけで、通常の `cargo build` / `cargo test` は Verus を必要としない。手順・反則封鎖・ミューテーション非空虚は [PDD Kit](../pdd/README.md)。

| 項目 | 内容 |
|---|---|
| 検証 | `python3 core/scripts/pdd-check.py --verify`（`verus --edition=2024 --crate-type=lib --no-cheating --output-json`）。`--no-cheating` が止めない抜け道は同じスクリプトの静的ゲートが禁じる |
| 非空虚 | `python3 core/scripts/pdd-check.py --verify --mutations`。`docs/pdd/mutants/*.json` の全ミュータントが検証エラーで落ちること。各ミュータントは `witness` に書いた関数、なければそのファイルのモジュールで判定する。witness のないミュータントの生存は crate 全体の `--no-cheating` 実行だけが決める |
| 頻度 | `core/scripts/verify.sh` が自己試験と静的ゲートを毎回、`.github/workflows/pdd-verus.yml` が検証・ミューテーション・レシートを実行 |
| 現況（`1fd887bc`） | 257 verified / 0 errors / 反則 0。ミュータント 177 / 177 撃墜 |

| カーネル | 証明する性質（意図書） | ミュータント | 本番の委譲先（RS-7 の監視対象） | 置き換えた Kani |
|---|---|---|---|---|
| `smoke` | 証明基盤の動作確認（PDD Kit の足場） | 4 | なし | なし |
| `ring` | 退避・台帳・pin 予算を任意長・`u64`/`u128` 全域で証明（[INTENT-001](../pdd/INTENT-001-ring-budget-and-eviction.md)） | 21 | `arb-storage/src/ring.rs`、`arb-core/src/state.rs`、`arbd/src/capture.rs` | K4 の拡張集合 8 本を退役 |
| `video_commit` | 映像先頭の復号性と確定前検査の整合 | 3（`ring.json` 内） | `arb-core/src/video_commit.rs` | なし（K15 は必須集合に残す） |
| `select` | 時刻 3 値選別・保存窓・保存とトリムの分割・実時間の閉区間導出を任意長で証明（[INTENT-002](../pdd/INTENT-002-time-selection-and-window-identity.md)） | 50 | `arb-core/src/selection.rs`、`save_window.rs`、`arbd/src/trim_range.rs` | K2 の拡張集合 5 本を退役 |
| `timeline` | 正規化・床検索・トリム交差・量子化・焼き込み境界列を任意長・`u64`/`i64` 全域で証明（[INTENT-003](../pdd/INTENT-003-media-trim-and-quantize.md)） | 99 | `arb-media/src/timeline.rs` | なし（K10・K13・K25 は異種交差として必須集合に残す） |
| `axis` | 校正の有効範囲、端点、全 i32 軸の単調性・最近接丸め・ドライバー特例（[INTENT-004](../pdd/INTENT-004-touch-axis-projection.md)） | 14 | `arbd/src/touch_calibration.rs` | K6-Axis の拡張 2 本。固定軸の必須 10 本を保持 |
| `tile` | 全 u32 寸法の範囲・向き・最近接比率・短辺の単調性（[INTENT-005](../pdd/INTENT-005-tile-fit.md)） | 14 | `arb-media/src/jpeg.rs` | K23 の拡張 1 本。必須の境界検査を保持 |
| `ticks` | 正の全 timescale の飽和変換・単調性・ゼロ方向への丸めと、500 MHz 以下での非飽和往復（[INTENT-006](../pdd/INTENT-006-tick-conversion.md)） | 19 | `arb-media/src/mp4.rs` | K9 の tick 拡張 5 本。必須の timescale 1 を保持 |
| `clock` | boot epoch の形の保存（取り込み・履歴の切り詰め）、monotonic の写像（対の内側と外側、順序の上界 F1）、logcat 壁時刻の写像（因果の上限、囲む対による推定、区間候補の絞り込み）を任意長・`i64`/`u64` 全域で証明（[INTENT-007](../pdd/INTENT-007-clock-mapping.md)） | 133 | `arb-core/src/time.rs`（`.sleep_offset_ns()`・`.wall_offset_ns()` のオフセット算術、monotonic をキーにした二分探索（`partition_point`・`binary_search*`）、`triples`・`wall_jump_indices` の直接変更と代入を禁止。K22 の boottime をキーにした `partition_point` は対象外） | K3 の拡張集合 5 本を退役（K3 の 15 本は異種交差として必須集合に残す） |
| `stride` | タッチ軌跡の間引きで残す添字（長さ・狭義単調増加・両端の保持・厳密な式）を全 `usize` で証明（[INTENT-008](../pdd/INTENT-008-touch-decimation.md)） | 15 | `arb-core/src/gesture.rs`（歩幅の式 `as u128 /` を禁止） | なし（K7 の 17 本は異種交差として必須集合に残す） |

### 2.6 `kani-extended` の退役計画

Kani の必須集合は、Verus で証明した核を別のソルバー（CBMC）で確かめる軽量な X1 交差として残す。拡張集合は次の順で空にし、空になった時点で `pdd-kani.yml` の `kani-extended` ジョブと各 crate の `kani-extended` 機能を削除する。

| 状態 | 対象 | 扱い |
|---|---|---|
| 退役済み（2026-12-03、13 本） | K2 の 5 本（`k2_select_records_equals_trim_with_empty_sidecar_n2` / `_n3`、`k2_prior_sidecar_none_main_two` / `_one_consumes_budget_first` / `_two_consumes_budget_first`）、K4 の 8 本（`k4_ring_eviction_plan_extreme_u64_n1`〜`_n4`、`k4_ring_eviction_plan_realistic_sizes_n2`〜`_n4`、`k4_slice_plan_extreme_u64_n2`） | `arb_verified::select`・`arb_verified::ring` が任意長で証明済み。元の `Vec` 経由の形は CBMC のメモリ不足・時間切れ、または CI での時間の余裕不足で、必須集合に入れられなかった |
| Verus 移管待ち | K3（`ClockTimeline` 全体 4 本と 3 triple・飛びあり 1 本、計 5 本）、K6-Axis（`arbd` の `Axis::project` 2 本）、K9 の `ticks_to_ns`（5 本）、K23（`fit_within` の丸め 1 本） | 整数の乗除算・列の問題で、次の Verus 移管（K14・K22 の昇格と合わせて）の対象 |
| 方針の決断待ち | K6 の `f64` 4 本（`arb-core`）、K9 の `avcc_sample_to_annexb`（1 本） | `f64` は Verus の対象外。§1.6 の規律 1 に従い、定義域を絞って必須化するか TCB として下位のハーネス（G3・M2）へ委譲する |

## 3. 実測結果

2026-11-25、macOS arm64（Apple Silicon、10 コア）で計測した。Kani 0.68.0 / CBMC 6.11.0 / CaDiCaL 3.0.0、Miri は nightly（2026-11-23）。CI の Linux ランナーでの所要時間は `pdd-kani.yml` の実行で確かめる。

### 3.1 Kani 必須集合（`cargo kani -p <crate> -Z stubbing`）

| crate | 結果 | ハーネスごとの検証時間 |
|---|---|---|
| `arb-core` | 79 / 79 成功（実時間 537.5 秒） | K1 8 本 0.3〜1.1 秒、K2 `n1` 23.3 秒、K3 `pc_sync` 4.5 秒・`elapsed` 0.9 秒・スライス層 13 本 1.1〜26.6 秒（最長は `jump_between_read_*` の 4 本）、K4 `realistic_sizes_n1` 22.3 秒、K5 `every_table_edge` 8.3 秒・`bundle_lifecycle` 0.1 秒・`apply_matches_transition_table` 24 本 4.4〜15.6 秒、K6 `physical_one_pixel` 1.1 秒・`bounds_and_domain` 1.2 秒・単調性 9 本 0.3〜4.9 秒、K7 `empty_and_single` 0.2 秒・`touch_slop` 0.2 秒・`decimate` 15 本 0.5〜3.7 秒 |
| `arb-os` | 5 / 5 成功（7.3 秒） | K8 各 0.1〜5.2 秒 |
| `arb-adb` | 2 / 2 成功（11.8 秒） | K9 wire 6.1 秒・3.4 秒 |
| `arb-media` | 12 / 12 成功（158.9 秒） | K9 `ticks_exact_ts_1` 24.3 秒（乗算オラクル。旧オラクルは 28.3 秒）、`iter_boxes` 23.4 秒、`parse_stts` 17.7 秒・`stts_rejects_truncated` 11.1 秒、`parse_stsc` 14.4 秒・`stsc_rejects` 12.9 秒、`parse_stsz_bounded_by_file` 17.0 秒・`explicit_sizes` 8.8 秒・`stsz_rejects_truncated` 7.3 秒、`checked_entry_count` 1.0 秒、mux_av 5.3 秒・1.6 秒 |
| `arbd` | 10 / 10 成功（48.5 秒） | K6 `axis_project_range_and_endpoints_span_*` 5 本 3.5〜6.1 秒、`axis_project_monotonic_span_*_display_pixels` 5 本 2.3〜7.9 秒 |

PDD-Next で K2・K4 のスライス層 10 本と K12 の 5 本を必須集合に加えた（2026-11-25、同じ macOS arm64、`develop` `6103996a` との統合後）。必須集合は 118 本から 128 本になった（`arb-core` 86 → 96、`arb-media` 15 → 20、`arbd` 10・`arb-os` 5・`arb-adb` 2 は不変）。`cargo kani -p arb-core -Z stubbing` は 96 / 96 成功（実時間 687.6 秒。最長は K3 `jump_between_read_after_jump_wall_rollback` の 28.3 秒）で、K2 スライス層は 1.7〜2.6 秒、K4 スライス層は `n2` の 4 本が 3.0〜8.6 秒、`extreme_u64_n1` が 4.0 秒。`cargo kani -p arb-media -Z stubbing` は 20 / 20 成功（実時間 237.2 秒）で、K12 は `frame_and_gop_byte_budget` 7.9 秒、`forward_window_eviction` 4.6 秒、`sequential_forward_decode` 19.6 秒、`backward_or_cross_gop_seek` 9.8 秒、`filmstrip_cache` 18.6 秒。`--features kani-extended --only-codegen` は `arb-core`・`arb-media` ともコンパイルできた。15 本の `kani::cover!` 41 件はすべて SATISFIED。ハーネス本体の性質の表明で UNREACHABLE になったのは、`k4_slice_plan_n2_pinned_pinned` の退避ループ内の表明（`REQ-04 pin protection`、`oldest-first order`、`no over-eviction` など。2 本ともピン留めで退避可能なチャンクがなく、このハーネスでは「何も退避しない」を表明する）だけで、同じ表明は他の `n2` 3 本で到達する。ほかに報告されるのは構造上の死にコード（要素 0 件の配列、`P = 0` での既存サイドカー側の分岐、`j == 0` で短絡する直前要素の参照、`n = 1` での `stable_sort_stub` のループ本体、K12 filmstrip のエントリ解析部と std の `fmt::Arguments::from_str` 内部）だけである。`kani::assume` は入力域の限定（予算 `1..=isize::MAX`、GOP の範囲が溢れない、GOP ID が互いに素なフレーム範囲を指す、窓の不変条件）だけで、`assume(false)` 相当はない。下の変異表の K2・K4・K12 の 9 件は手元で 1 件ずつ入れ、各 1 本のハーネスを `-Z concrete-playback --concrete-playback=print` 付きで実行した。`plan_refs` の古さ比較を逆にする変異だけは `pinned_unpinned`（退避可能 1 件で順序が効かない）では成功のまま残り、`unpinned_unpinned` で検出した。ほかの 8 件は表のハーネスで FAILED になり、具体的な反例の値も得た。各変異は確認後すぐに `git checkout` で戻し、差分がないことを確認した。

PDD G8 で K11 の 5 本を `arb-core` の必須集合に加えた（2026-11-25、同じ macOS arm64）。`cargo kani -p arb-core -Z stubbing` は 84 / 84 成功（実時間 528.7 秒。最長は K3 `jump_between_read_inside_jump_wall_forward` の 26.6 秒）。K11 は `g8_1` 0.04 秒、`g8_2` 0.04 秒、`g8_4` 0.07 秒、`g8_9` 0.05 秒、`g8_6` 0.23 秒で、すべて 60 秒の基準に十分収まる。K11 の性質の表明で UNREACHABLE になったものは 0 件（`g8_6` で報告される 1 件は std の `fmt::Arguments::from_str` 内部）。

互換方式の追加時に K11 全 7 本を再実行し、失敗 0、UNREACHABLE 0 を確認した。互換方式の下限を 30 から 31 に変更すると `k11_output_compat_api_floor` が失敗し、方式変更時の世代更新を無効にすると `k11_explicit_source_change_retries_audio` が失敗する。これらはホストの判定を検証する。OEM 端末での録音可否・消音・停止後の復帰は実機スモークで確認する。

K13 の macOS arm64 実測（2026-11-26、Kani 0.68 / CBMC 6.11）。arb-media 必須集合は既存 20 本と新設 5 本の計 25/25 が成功し、最長は 44.21 秒。範囲と正長 1.45 秒、総尺保存 4.09 秒、表示同値 4.59 秒、不正範囲 1.89 秒、量子化 6.42 秒。6 個の cover はすべて SATISFIED、ハーネス本体の性質表明で UNREACHABLE は 0 件。区間の証明では本番の `trim_intervals` が返す列を直接走査する。`Vec` の確保、MP4 の読み書き、コーデックは証明範囲の外にある。

K20 は `core/scripts/pdd-kani.sh arb-core --harness k20_` で 2/2 成功、cover 3/3 到達（macOS arm64、Kani 0.68 / CBMC 6.11）。600 秒窓で 1 ms と 10,000 ms の要求、および 0 ms で上限まで従来窓を維持するケースを含む。

K14 の macOS arm64 実測（2026-11-27、Kani 0.68 / CBMC 6.11）。`cargo kani -p arb-core -Z stubbing --harness k14_` は 5/5 成功（実時間 14.2 秒）。`none_without_coverage` 0.74 秒、`selects_latest_valid_pre_window_frame` 0.79 秒、`rejects_boot_session_or_dims_mismatch` 0.81 秒、`coverage_duration_bounded_and_monotone` 2.35 秒、`ledger_beacon_extends_only_within_gap` 4.00 秒。8 個の cover（引き継ぎの成立・拒否、後続フレームがある中間フレームの選択、古い一致フレームが存在する不一致、2 本目の区間による被覆増加、窓全体の被覆、ビーコンによる延長・途絶による終了）はすべて SATISFIED、K14 ファイル内の性質表明で UNREACHABLE は 0 件。必須集合は 138 本から 143 本になった（`arb-core` 96 → 101）。`arb-media` 必須集合 25/25 は本変更後も成功した。

K15 の macOS arm64 実測（2026-11-28、Kani 0.68 / CBMC 6.11）。`cargo kani -p arb-core -Z stubbing --harness k15_` は 3/3 成功（実時間 6.4 秒）。5 個の cover（孤立先頭の破棄、復号できるフレームなし、`partial` の書き出し、全枚破棄による `absent`、ファイルのない宣言の拒否）はすべて SATISFIED、K15 ファイル内の性質表明で UNREACHABLE は 0 件。必須集合は 143 本から 146 本になった（`arb-core` 101 → 104）。

K18 の macOS arm64 実測（2026-11-28、Kani 0.68 / CBMC 6.11）。`cargo kani -p arb-core -Z stubbing --harness k18_` は 1/1 成功（検証 2.0 秒）。3 個の cover（深いアプリ行の追加、先頭 10 行内のアプリ行、長いスタックでアプリ行なし）はすべて SATISFIED。最初の形（`Vec` に位置を集めて `contains` で照合）は 15 分たっても SAT 段が終わらなかったため、選択を割り当てのない `StackTopPlan`（先頭数・最初のアプリ位置・追加位置）に分け、本番の `enrich_crash_marker` はこの計画どおりに `0..head` と追加位置の行を並べる。

K23 の macOS arm64 実測（2026-11-29、Kani 0.68 / CBMC 6.11）。`core/scripts/pdd-kani.sh arb-media --harness k23_fit_within_bounds_without_overflow` は 1/1 成功（検証 0.93 秒、実時間 2.6 秒）。4 個の cover（収まる画像、横長の縮小、縦長の縮小、短辺の 1 px への切り上げ）はすべて SATISFIED。最初の形（記号的な箱の辺と、最も近い整数への丸めを同じハーネスで表明）は `u128` 積で 9 分、`u64` 積・箱の辺 1,024 固定でも 5 分を超えて終わらなかったため、丸めの性質を拡張集合へ分けた。拡張集合の `k23_fit_within_rounds_to_the_nearest_ratio` は `--features kani-extended` で 15 分の打ち切りに達した（未証明。proptest で標本検査）。

K10 追加時の macOS 実測は `arb-media` 15/15 成功、正規化 0.42 秒・フレームとトリム 0.57 秒・比率 0.40 秒。K10 のハーネス本体の性質表明はすべて到達した。以下は K10・K11 追加前の比較記録。

必須集合は 28 本から 108 本になった（`arb-core` 16 → 79、`arb-media` 5 → 12、`arbd` 0 → 10、`arb-os` 5・`arb-adb` 2 は不変）。`arb-core` と `arb-media`・`arbd` は並行して実行したため、各値は単独実行より長めに出ている可能性がある。CI の Linux ランナー（`ubuntu-latest`）では手元のおよそ 1.5〜4 倍かかり、実行ごとのばらつきも大きい。統合前のブランチでの実行 45527036398 では `kani (arb-core)` ジョブが約 19 分（ハーネス最長は K4 `extreme_u64_n1` 68.1 秒、次いで K3 `jump_between_read_before_jump_wall_rollback` 53.9 秒、K4 `realistic_sizes_n1` 53.5 秒）。統合後の `develop`（`85bac571`）での実行 45536400328 では 108 本すべて成功し、`kani (arb-core)` ジョブは 21.7 分、`arb-media` 6.3 分、`arbd` 2.1 分で、タイムアウト 180 分に対して十分な余裕がある。ただしこの実行では K3 `jump_between_read_inside_jump_wall_forward` が 98.5 秒（手元 5.7〜26.6 秒）、K4 `realistic_sizes_n1` が 63.4 秒、K3 `jump_between_read_after_jump_wall_forward` が 60.5 秒と 60 秒を超え、以前から必須の K2 `n1` も 54.7 秒だった。昇格の基準は手元の 60 秒とし、CI の値は記録にとどめる。K4 `extreme_u64_n1` は、手元 24 秒で基準内だが、CI で 68 秒かかり 1 本 17 秒（手元）を切る分割も見つからなかったため、保守的に拡張集合へ戻した（2026-12-03 に退役。§2.6）。

ハーネス本体の `assert` で UNREACHABLE になったものはない。例外は K1 の参照オラクルの `i128` 溢れ検査（構造上溢れない）と `variant == 2` 専用の表明（`k1_unanchored_always_uncertain` でのみ到達）、K2 `n1` の順序保持ループ（要素 1 件では到達せず、`n2`/`n3` は拡張集合）、K4 `n1` での `stable_sort_stub` のループ本体（長さ 1 以下のスライスでは回らない。TCB-13）だけで、今回昇格したハーネスの性質の表明には 0 件である。`kani::cover!` 4 件（stts の上限到達、stsc 2 エントリ、stsz 定数サイズ複数・明示サイズ 2 件）はすべて SATISFIED。`kani::assume` はハーネスの前提（入力域の分割、ingest の不変条件、性質の前件）にだけ使い、`assume(false)` 相当の空疎な前提はない。

昇格したハーネスが本番コードのバグを検出することを、1 行の変異を入れて確かめた（確認後すぐに元に戻し、差分が変異前と同一であることを確認）。

| 区分 | 変異（本番コード） | 検出したハーネス | 失敗した表明 |
|---|---|---|---|
| K2 | `selection.rs` `try_quarantine`: バイト上限 `next_bytes <= max_unanchored_bytes` → `<` | `k2_slice_prior_sidecar_one_consumes_budget_first` | `admitted record emitted`、`emitted in input order to its lane` |
| K2 | `selection.rs` `partition_with`: ingest 近接の上端 `ingest <= prox_hi` → `<` | `k2_slice_select_records_partition_empty_sidecar_n2` | `admitted record emitted`、`truncated count` |
| K3 | `time.rs` 飛びの中の読み取り: `min_boottime_ns: i64::MIN` → `before.boottime_ns` | `k3_slice_map_logcat_wall_two_triples_jump_between_read_inside_jump_wall_forward` | `read inside a jump: bounded by (i64::MIN, read]` |
| K4 | `state.rs` `plan`: 空き容量判定の `host_free_bytes.saturating_sub(incoming_bytes)` → `host_free_bytes` | `k4_ring_eviction_plan_realistic_sizes_n1` | `free.saturating_sub(incoming) >= min_free_disk_bytes` |
| K4 | `state.rs` `plan_refs`: 同時刻の決着 `a.chunk_id.cmp(&b.chunk_id)` → `b.chunk_id.cmp(&a.chunk_id)` | `k4_slice_plan_n2_unpinned_unpinned` | `oldest-first order`、`oldest-first prefix` |
| K4 | `state.rs` `plan_refs`: 古さの比較 `a.created_cont_ns.cmp(&b.created_cont_ns)` → `b.…cmp(&a.…)` | `k4_slice_plan_n2_unpinned_unpinned`（`pinned_unpinned` は退避可能 1 件で順序が効かず成功のまま） | `oldest-first order`、`oldest-first prefix` |
| K4 | `state.rs` `plan_refs`: 前詰めの条件 `is_evictable()` → `status == Closed`（ピンを無視） | `k4_slice_plan_n2_pinned_unpinned` | `REQ-04 pin protection`、`evicts evictable chunks only` |
| K5 | `state.rs` `Retarget`: `trim().is_empty()` → `is_empty()` | `k5_save_job_apply_matches_transition_table_failed_retryable_path_blank_pins1` | `empty retarget rejected` |
| K6 | `gesture.rs` `map_touch_to_frame`: `x / dw` → `(dw - x) / dw` | `k6_monotonic_x_any_f64_pow2_1024_to_512` | `monotonic non-decreasing` |
| K7 | `gesture.rs` `decimate`: `/ (cap - 1)` → `/ cap` | `k7_decimate_keeps_endpoints_and_cap_len5_cap3` | `last sample kept` |
| K9 | `mp4.rs` `parse_stsz`: 明示サイズの読み取り位置 `12 + i * 4` → `8 + i * 4` | `k9_parse_stsz_explicit_sizes_fit_box` | `sizes[i] == u32::from_be_bytes(...)` |
| K10 | 表示フレームの二分探索で `PTS <= t` を `PTS < t` に変更 | `k10_frame_and_trim` | PTS が 65536 ns の境界で前フレームを返し、区間被覆の表明が失敗（具体的反例を取得） |
| K11 | `audio_policy.rs` `api_is_below_audio_floor`: `level < MIN` → `level <= MIN` | `k11_g8_1_api_33_plus_is_never_api_below_min` | `API >= 33 is never api_below_min` |
| K11 | `audio_policy.rs` `api_is_below_audio_floor`: `level > 0 &&` を削除 | `k11_g8_2_unknown_api_is_never_api_below_min` | `unknown API is never api_below_min` |
| K11 | `audio_policy.rs` `plan_launch`: `if input.runtime_disabled` → `if input.runtime_disabled \|\| input.api.is_none()` | `k11_g8_2_unknown_api_is_never_api_below_min` | `unknown API asks for audio` |
| K11 | `audio_policy.rs` `plan_launch`: スティッキー判定を API 下限判定より前へ移動 | `k11_g8_4_api_28_to_32_degrades_to_video_and_logs` | `API 28..=32 is proactively off` |
| K11 | `audio_policy.rs` `evaluate`: `Disabled` の `video_expected` を `!logs_only` → `true` | `k11_g8_9_disabled_modes_ignore_every_outcome` | `video only without logs_only` |
| K11 | `audio_policy.rs` `is_fatal`: `Code1 \| LaunchFailedAudioOk` → `Code1` | `k11_g8_6_fatal_audio_failure_is_sticky_until_restart` | `a fatal boot never relaunches audio=true` |
| K12 | `playback.rs` `reuses_forward_window`: `target >= next` → `target > next` | `k12_sequential_forward_decode_avoids_idr_restart_even_over_128mib` | `+1 step keeps the cursor` |
| K12 | `playback.rs` `advance_forward_window`: 退避条件 `cached_bytes.saturating_add(frame.bytes()) > max_bytes` → `*cached_bytes > max_bytes` | `k12_forward_window_eviction_keeps_cached_bytes_within_budget` | `cached_bytes <= max_bytes`、`window is contiguous` |
| K12 | `playback.rs` `full_gop_exceeds_budget`: `estimate > max_bytes` → `>=` | `k12_frame_and_gop_byte_budget_no_overflow_and_bounded` | `exact 128 MiB decision` |
| K12 | `playback.rs` `from_bytes`: 指紋比較から `&source_digest != expected_source_digest` を削除 | `k12_filmstrip_cache_rejects_mismatched_content_digest` | `accepted exactly on ARBFS002 with a full fingerprint match` |
| K13 | OUT の二分探索で `p < out_time_ns` を `p <= out_time_ns` に変更 | `k13_time_range_trim_valid_bounds_and_positive_durations` | OUT が第 2 フレームの開始 48870 ns と一致すると、末尾に 0 ns のフレームを含む |
| K13 | 不正範囲判定で `in_time_ns >= out_time_ns` を `in_time_ns > out_time_ns` に変更 | `k13_time_range_trim_rejects_invalid_ranges` | IN = OUT = 70816 ns の空区間を受理する。両変異とも concrete playback で反例を取得し、復元済み |
| K14 | `coverage.rs` `select_carry_in`: `c.contains_span(f_prev.ts_ns, w0_ns)` → `c.start_ns <= f_prev.ts_ns`（`W0` までの被覆を見ない） | `k14_carry_in_none_without_coverage` | `uncovered span must never carry in` |
| K14 | `select_carry_in`: `rposition` → `position`（最も古い窓前フレームを選ぶ） | `k14_carry_in_selects_latest_valid_pre_window_frame` | `a later pre-window frame replaced it` |
| K14 | `select_carry_in`: キー一致 `c.key == f_prev.key &&` を削除 | `k14_carry_in_rejects_boot_session_or_dims_mismatch` | `selected frame must share the covering interval's key` |
| K14 | `coverage_duration_in_window`: `cursor = end` → `cursor = start`（重なりを二重計上） | `k14_coverage_duration_bounded_and_monotone` | `0 <= cov <= window_len` |
| K14 | `StreamCoverage::observe_alive`: 途絶判定 `<= self.max_gap_ns` を常に真にする | `k14_ledger_beacon_extends_only_within_gap` | `snap[0].end_ns == t0`。5 変異とも反例を取得し、元のファイルとバイト一致で復元済み |
| K15 | `video_commit.rs` `decodable_start`: `position(\|&k\| k)` → `position(\|&k\| !k)` | `k15_decodable_start_is_the_first_decodable_frame` | `the kept head is a keyframe`、`None only when nothing is decodable` |
| K15 | `saved_video_track`: `!written \|\| kept == 0` → `kept == 0`（ファイルなしで枚数を残す） | `k15_saved_track_always_passes_the_commit_check` | `no frames without a written file` |
| K15 | `check_video_commit`: `DeclaredWithoutFile` の判定を削除 | `k15_commit_check_matches_the_oracle` | `commit check matches the oracle`。3 変異とも反例を取得し、元のファイルとバイト一致で復元済み |
| K18 | `crash_detail.rs` `plan_stack_top`: 追加条件 `pos >= head` → `pos > head`（11 行目のアプリ行を落とす） | `k18_stack_top_keeps_the_first_app_frame_within_the_cap` | `first_app_frame is in stack_top`。反例を取得し、元のファイルとバイト一致で復元済み |
| K6-Axis | `touch_calibration.rs` `Axis::project`: `value.min(last_pixel)` → `value.min(self.pixels)` | `k6_axis_project_range_and_endpoints_span_0_1080` | `0 <= p && p <= pixels - 1`、`max maps to last pixel` |

### 3.2 Kani 拡張集合（未証明）

次の 18 本は必須集合に入れていない（`--features kani-extended --only-codegen` で 3 crate ともコンパイルできることは確認済み）。以前は 31 本だったが、2026-12-03 に K2 の 5 本と K4 の 8 本を退役した（§2.6）。原因は二つに分かれる。

- **SAT 段の時間**: 記号的な 64/128 ビットの乗除算。`ticks_to_ns`（定数 90000 / `u32::MAX` の 128 ビット除算器、単調性は 128 ビット積 2 つの突き合わせ）、`Axis::project`（記号的な除数 `max - min`）、K6 の非 2 冪の定数・記号寸法による `f64` 除算（10 分超・5 分超）。
- **メモリ不足（OOM）**: 記号長のスライス・`Vec`・`BTreeMap` の展開。K3 の `ClockTimeline` 全体（triple 1 本でも 30 GB 超）と 3 triple・飛びあり、`avcc_sample_to_annexb`（NAL スライスの読み戻しで 4 バイト入力でも 7 GB 超）。

- `arb-core`（9）: K3 `map_device` 3 本・`map_logcat_wall`・`slice_map_logcat_wall_three_triples_with_jumps`、K6 `map_touch_to_frame_bounds_and_monotonic`・`monotonic_x_integer_pixels_symbolic_dims_le_4096`・`monotonic_x_any_f64_1080_to_460`・`monotonic_y_any_f64_2400_to_1024`
- `arb-media`（7）: K9 `avcc_sample_to_annexb`・`ticks_exact_ts_90000`・`ticks_exact_ts_u32_max`・`ticks_monotone` 3 本、K23 `fit_within_rounds_to_the_nearest_ratio`
- `arbd`（2）: K6 `axis_project_range_and_endpoints`・`axis_project_monotonic`（記号的な `(min, max)`）

`kani-extended (arb-media)` ジョブは、最初に走る `k9_avcc_sample_to_annexb_bounded` が CBMC のメモリを使い切った時点でランナーごと停止する（2026-11-25 の `workflow_dispatch` 実行で exit 143）。このジョブは記録用（`continue-on-error`）であり、同じジョブ内の `ticks_*` 5 本はその実行では結果が出ていない。

### 3.3 Stateright・Proptest・Miri・構造ガード

| 層 | 結果 |
|---|---|
| Stateright | S1 一意状態 1,016,640（総 7,330,826、2.5 秒）、S2 74,988（587,713、0.4 秒）、S2 GC 56（125、1 ms）、S3 16,590（78,470、0.1 秒）、S3 attach 54（112、1 ms）、S4 405（1,277、4 ms）、S5 762（3,265、4 ms）。`always` 全性質に反例なし、`sometimes` 全性質に到達例あり。S2 の「レガシーと非 ARB staging は不変」と「物理削除は管理下・非レガシーのみ」は、GC 判定から形式（`!legacy`）を外す変異、場所（`managed`）を外す変異、staging 清掃から所有者印の確認を外す変異のいずれでも反例が出ることを確かめた |
| Proptest | G1〜G7 は `cargo test --workspace` で全件成功（既定試行回数） |
| Miri | M1 `arb-os shm::` 5 件成功・FS/mmap の 7 件は除外（109 秒）、M2 `arb-core` 94 件成功（`PROPTEST_CASES=8`、87 秒、2026-11-27。被覆台帳・引き継ぎ選択・表示開始の試験を含む）、M2 `arb-media mp4::` 2 件成功・FS の 2 件は除外（23 秒）。未定義動作・データ競合の報告なし |
| Konsist | `ArchitectureKonsistTest` 7 件成功（KON-1〜KON-6 と走査範囲の確認。KON-6 は PDD G8 で追加し、`ArbViewModels.kt` に「音声キャプチャ非対応」の文字列を書き戻すと失敗することを確認）。`buildPlugin` の配布 ZIP に `konsist` も JUnit などのテスト専用 JAR も含まれない |
| 構造ガード | `check-architecture.py` は RS-1〜RS-7 違反 0、RPC 45 件がクライアントと一致。`--self-test` の RS-7 自己試験は全ラッパで成功し、`arb-storage/src/ring.rs` に `saturating_add(u128::from` を注入すると RS-7 で失敗、`#[cfg(test)]` 内の同じ式では成功する |
| ライセンス | `check-licenses.py` は 351 パッケージで GPL/AGPL 違反 0 |

## 4. TCB 公理（TCB-01〜TCB-28）

各公理について、(a) 依存する形式層、(b) 公理を実環境で固定する自動テスト、(c) 未検証の境界を記す。

| ID | 公理 | (a) 依存する層 | (b) 固定する自動テスト | (c) 未検証の境界 |
|---|---|---|---|---|
| TCB-01 | 親の終了（`dispose` / `SIGKILL` / `TerminateProcess`）で stdin パイプの書き込み端が閉じ、子のブロッキング読み取りに EOF が届く | S1 | `core/crates/arbd/tests/parent_bound_lifecycle_e2e.rs::parent_pipe_eof_shuts_arbd_down_cleanly_and_frees_the_next_start`、`core/crates/arb-tray/tests/parent_bound_lifecycle.rs::parent_pipe_eof_quits_the_tray_and_releases_its_lock` | 実 IDE の強制終了と電源断は Stage 3（3 OS 実環境 / Devin ゲート）でのみ確認 |
| TCB-02 | stdin パイプ書き込みハンドルは他の IDE 子プロセスに継承されず、複数 IDE 間で tray を再取得できる | S1 | `core/crates/arb-tray/tests/parent_bound_lifecycle.rs::without_the_flag_stdin_eof_does_not_quit_a_standalone_tray` | 複数 IDE 同時起動の実機挙動は Stage 3 |
| TCB-03 | 同一ボリュームの非置換原子リネーム（`renamex_np`/`renameat2`/`MoveFileExW`）と `fsync_dir` の耐久性 | S2、G2 | `core/crates/arb-os/src/fs.rs::tests::fallback_rename_no_replace_falls_back_when_hard_link_is_unsupported`、`core/crates/arb-storage/tests/pdd_g2_ring_crash_props.rs` | 物理的な電源断・ディスクのキャッシュ偽装は未検証 |
| TCB-04 | SQLite WAL の ACID 耐久性、`SQLITE_OPEN_READ_ONLY` + `PRAGMA query_only=ON` によるレガシー読み取り専用不変性 | S2、G1、G2 | `core/crates/arb-storage/tests/storage_integration.rs::catalog_gc_protects_legacy_ro_and_active_job_targets_and_supports_retry_job`、`core/crates/arb-storage/tests/pdd_g1_catalog_props.rs` | SQLite 自体の正しさと電源断時の WAL 復旧は信頼 |
| TCB-05 | Rust `AtomicU64`（Release/Acquire）と JVM `VarHandle` の mmap 越し可視性と順序 | K8、M1、G7 | `core/crates/arb-os/src/shm.rs::tests::m1_one_writer_two_readers_multi_generation_is_race_free`、`ide-plugin/client-core/src/test/kotlin/io/github/shinma06/arb/shm/ShmFrameRingReaderTest.kt::seqlockPreventsTornFramesUnderConcurrentWriter` | プロセス間・言語間のメモリモデルは Miri の対象外。ARM（Apple Silicon）実機での弱順序は Stage 3 |
| TCB-06 | OS の同一ユーザーローカル IPC 認証（Unix `0700` + `SO_PEERCRED`/`LOCAL_PEERCRED`、Windows DACL + SID 一致） | S1（ハンドオーバー認可） | `core/crates/arb-os/src/ipc.rs::tests::uds_round_trip_multi_message_ndjson_and_permissions` | 他ユーザーからの実攻撃、Windows のポリシー差は未検証 |
| TCB-07 | ホストの連続／単調時計（`CLOCK_BOOTTIME`/`CLOCK_MONOTONIC_RAW`/`GetTickCount64`）がサスペンドと再起動を通じて仕様どおり振る舞う | K3、S2、G2 | `core/crates/arb-os/src/clock.rs::tests::host_clock_is_monotonic_over_ten_thousand_samples` | 実サスペンド・実再起動は Stage 3 |
| TCB-08 | Android ADB / `scrcpy-server` / `getevent` / `logcat` / OEM MediaCodec の API 28–37 での意味 | K9（wire）、S3、G6 | `core/crates/arb-adb/tests/pdd_g6_stream_fault_props.rs` | 物理 USB 端末と OEM 差は未検証（エミュレータのみ） |
| TCB-09 | VideoToolbox / OpenH264 FFI のメモリ安全性と外部プレイヤー（QuickTime / Chrome / Edge / VLC）での再生互換 | K9（mp4）、G3 | `core/crates/arb-media/tests/media_pipeline.rs::mux_parse_and_index_exact_frames_and_gops`、`core/crates/arb-media/tests/audio_pipeline.rs::round_trip_mux_and_open_verifies_exact_packets_asc_faststart_and_zero_elst` | FFI 内部は Miri/Kani の対象外。外部プレイヤー再生は Stage 3 |
| TCB-10 | Android Studio 2026.2 / JBR ランタイム ABI、`dispose()` ライフサイクル、リフレクション対象、Compose/Skiko 描画 | KON-1..5、S1 | `ide-plugin/src/test/kotlin/io/github/shinma06/arb/ArchitectureKonsistTest.kt` | IDE 上の実描画と実ライフサイクルは VM IDE 受け入れ（[develop 受け入れ](../verifications/VER-31-pre-develop-acceptance-e2e.md)、[main リリースゲート](../verifications/VER-34-main-release-gate.md)、[実機手順](../testing/work-device-smoke-checklist.md)） |
| TCB-11 | FHD 30fps の体感遅延基準（open ≤ 1s、seek 0.2–0.5s、trim は数秒以内）を対象開発機で満たす | なし（性能は形式層の対象外） | `core/crates/arb-media/tests/media_pipeline.rs` | 実機ハードウェアでの計測は Stage 3 |
| TCB-12 | 配布 ZIP のバイナリ / JAR / `THIRD_PARTY_NOTICES.md` の法的来歴（GPL/AGPL/LGPL 0 件、PDD ツールは開発専用） | RS-1、ライセンス検査 | `core/scripts/check-licenses.py`、`core/scripts/package_distribution.py --self-test` | Kani・Miri・Stateright・Konsist は dev/test 依存でのみ使い、配布物に含めない（ZIP 構造検査で確認） |
| TCB-13 | `alloc::slice::stable_sort`（`<[T]>::sort_by` の本体）は正しい安定ソートである。K4 ではこれを挿入ソートのスタブに置き換える | K4 | `core/crates/arb-core/src/state.rs::tests::ring_planner_evicts_oldest_unpinned_closed_and_stops_on_storage_pressure`、`core/crates/arb-storage/tests/pdd_g2_ring_crash_props.rs`（G2） | 必須集合のうち `k4_slice_plan_n2_unpinned_unpinned` だけが長さ 2 のスライスでスタブの比較・交換を実行する（他の K4 必須ハーネスでは長さ 1 以下で、std と同じく何もしない）。比較関数は本番の `(created_cont_ns, chunk_id)` のまま検証するが、std のソートと挿入スタブの同値性は機械検証していない |
| TCB-14 | 解析結果（`Vec<u32>` / `MediaError` 内の `io::Error`）の drop は安全に終わる。K9 の表パーサ系ハーネスは戻り値を `ManuallyDrop` で保持し、drop glue を実行しない | K9（mp4） | `cargo test -p arb-media`、Miri M2（`arb-media mp4::`） | 解放処理は std の実装を信頼する。パーサ本体と `Ok`/`Err` の判定は本番コードのまま検証している |
| TCB-15 | `ClockTimeline::map_device_monotonic` / `map_logcat_wall` は `epochs.get(boot_id)` で選んだ boot epoch の `triples` / `wall_jump_indices` をそのまま抽出関数に渡し、抽出関数はそれを `arb_verified::clock` に渡す。`time.rs` はこの 2 つの列を空で作り、`clock::ingest_triple` と `clock::drain_oldest` 以外で書き換えない | K3、[INTENT-007](../pdd/INTENT-007-clock-mapping.md) | `core/crates/arb-core/src/time.rs` の `time` 単体テスト（`detects_reboot_and_forbids_cross_boot_interpolation` ほか）、Kani の K3 スライス層、RS-7（`time.rs` での列の変更メソッド呼び出しと代入を禁止。自己試験つき） | 信頼するのは標準ライブラリの `BTreeMap` の参照（別の boot の列を渡さないこと）だけである。同じ epoch 内の `monotonic_ns`・`boottime_ns` の非減少と、飛び添字の整合（狭義単調増加、`idx + 1 < len`）は、取り込みと切り詰めについて Verus が任意長で証明したため公理から外した（C-1）。RS-7 は正規表現の見張りで、可変参照を別名に束縛して書き換える形は検出しない |
| TCB-16 | logd の元の時刻・送信 PID/TID・ペイロード・端末 boot ID が再配信でも同一であり、SHA-256 が同じ記録を識別する。params → 同一 ID の pin → カタログの順で確定。待機中断後は pin の初期窓を一度だけ回復し、発行後の再配信はカタログ ID で抑止する | K20、S5、G5 | `interrupted_crash_autosave_is_requeued_once_on_startup`、`shutdown_during_post_roll_recovers_once_with_early_params`、`post_roll_keeps_the_crash_frame_and_cuts_off_at_disconnect_or_deadline` | 実機の logd 再配信時の同一性と物理電源断は未検証。過去のランダム ID のジョブには遡及しない |
| TCB-17 | 端末側 `scrcpy-server` 5.0.1 の音声ソケットの意味: `codec_id = 0` は `AudioCaptureException`（`AudioPlaybackCapture` の隠し API リフレクションまたは `registerAudioPolicyStatic` の失敗。非致命で映像は続く）、`codec_id = 1` はそれ以外の例外（致命でサーバーごと終了）。API 33 以上で再生音キャプチャが成功するかは端末・OEM の `AudioPolicy` 実装と、同時に動く他のキャプチャ（Running Devices のミラーリングなど）に依存する | K11、G8 | `core/crates/arbd/src/live_adb.rs::tests::g8_5_runtime_audio_failures_on_api33_carry_cause_and_stderr`、`core/crates/arb-adb/tests/pdd_g8_audio_args_props.rs` | `codec_id` の意味は同梱の `scrcpy-server-v5.0.1` の dex（`AudioEncoder.encode` の catch 構造、`AudioPlaybackCapture.checkCompatibility` の `SDK_INT < 33`）を読んで確かめたもので、機械検証していない。物理 Android 13 端末・OEM ごとの成否は未検証（エミュレータ E2E は API 37 のみ。手順は [実機スモーク](../testing/work-device-smoke-checklist.md) の 9） |
| TCB-18 | viewport の ns 値が Rust・JSON・JVM 間で同じフレームと終端を表し、Studio が単調時計から得た共通のメディア時刻を描画・操作に使う | K10、G3、Kotlin 決定論的時計 | `pdd_g3_media_props.rs` と `PlaybackControllerTest` が同じ 11 秒・61 枚のベクトルを読み、`ArbUiComponentsTest.vfrTimelineLayersAndGesturesUseOnePixelCoordinate` が各層の画素を検査 | Kani の有界証明は JVM・JBR・Compose の実装を含まない。旧 daemon・10 万枚超の CFR フォールバックは中間 PTS を推定する。10 万枚超で最終サンプル長が 0 の MP4 では、daemon は平均間隔を最終保持長として `timeline_duration_ns` を返すが、Studio は末尾長が不明なため epoch からの推定に戻り、両者の終端は一致しない。実画面の描画周期と入力遅延は Studio 受け入れで確認する |
| TCB-19 | CLI/MCP の `save_outcome_failed` と IDE の `SaveOutcomeResponse.savedBundleId` が同じ wire 応答を保存成功と判定する | 共有契約表、KON-7 | `ui-feedback-contract-table.json` の save_rows を arb-cli、PddContractTablesTest、PddUiFeedbackContractTest で検査 | 表にある状態と ID の組合せを検証。実 IDE での通知描画は受け入れ対象 |
| TCB-20 | `std::collections::VecDeque` の `front` / `get` / `push_back` / `pop_front` は FIFO の意味どおりに振る舞い、`GopLruCache` では GOP 全体のキャッシュ（`entries`）と前進窓（`cursor`）が同時に存在しない（全 GOP 経路は `cursor` を、窓の再起動は `clear()` で `entries` を捨てる）。`filmstrip.bin` の指紋は元トラックの SHA-256 で、`sha2` が正しく計算する | K12 | `core/crates/arb-media/tests/media_pipeline.rs::gop_lru_cache_hits_on_backward_and_forward_step_and_evicts_bounded`、`core/crates/arb-media/tests/media_pipeline.rs::filmstrip_cache_writes_externally_and_reloads_without_touching_source` | K12 は窓を固定長配列の FIFO モデルで、`fetch_forward` の再利用・再起動の分岐を `ForwardModel` で写して検証し、`VecDeque` 本体・`fetch_frame` 全体・実デコーダ・ファイル I/O・SHA-256 の計算は通さない。`entries` と `cursor` の排他は手で読んで確かめたもので、機械検証していない |
| TCB-21 | MCP の公開入出力契約と stdio 応答が一致する | mcp-tools-table.json | 実デーモンと arb-cli の非干渉 10 ツール（全版同一・`destructiveHint: false`）、撤去した 11 ツール名の `-32602`、型・必須・列挙値、Resources・Prompts・Tasks の終了状態を stdio_contract で検査 | 合成データで検証。実端末と外部エージェントの操作は受け入れ対象 |
| TCB-22 | adbd の service requested 行を logd が付けた UID 0・2000 とタグで認証できる | 注入要求の時刻・件数 | API 37 AVD で確認。K17 の UID・座標境界と共有コマンド表 | API 28〜36 と OEM 端末の書式・出力は未検証。対話シェル内・非 ADB 注入は観測範囲外 |
| TCB-23 | API 37 の実測では `am_crash` の先頭は `[pid,user]`、従来形式は `[user,pid]`。両方が正なら同一 boot・プロセスの ±2 秒の FATAL 行で照合する。既存の保存物も読取時に照合し、根拠がなければ保存値を保持する。根拠は `crash-detail-table.json` の CD-API37。logd が付ける UID と、プロセス終了を書くシステムの書式の意味。`ActivityManager`（system_server、UID 1000）の `Force stopping <pkg> appid=… user=…: <理由>`・`Killing <pid>:<proc>/<uid> (adj N): <理由>`（新しい API は `stop <pkg> due to …`、古い API は `stop <pkg>`）・`Process <proc> (pid N) has died: <状態>`・`ANR in <proc>`（`PID:`・`Reason:` は同じレコードか直後の行）、lmkd（API 29 以降の UID 1069、タグ `lowmemorykiller`）の `Kill '<proc>' (pid), uid …, oom_score_adj …; reason: …`、events の `am_kill`（30023、`[User,PID,Process,OomAdj,Reason]`、API により末尾に数値の Rss）・`am_proc_died`（30011、API 28 は 3 項目、以降は OomAdj・ProcState が続く）・`am_anr`（30008、`[User,pid,Package,Flags,reason]`） | G9、共有表 `crash-detail-table.json` | `core/crates/arb-core/tests/crash_detail.rs` が表の全行（偽装 UID 10xxx の拒否、force-stop 2 行の統合、クラッシュ直後の has died の抑止、UID 未報告の events の採用を含む）を検査 | 合成ログで検証。実機の API 28〜37・OEM での書式差、API 28 のカーネル lowmemorykiller（kmsg のみで logcat に出ない）、UID を報告しない端末でのテキスト行（採用しない）は未検証 |
| TCB-24 | 端末の `CLOCK_BOOTTIME` とホストの連続時計の相対ドリフトは 200 ppm 以内、端末の triple（boottime・monotonic・realtime）とホストの時計標本（連続・壁時計）はそれぞれ 1 ms 以内のずれで読まれ。旧形式では窓終端からトリガー壁時計の記録までの遅延に上限を置けず、`trigger_estimate` の半幅にはこの遅延を含めない（`trigger_delay_unbounded: true`） | K22（包含の前提） | `core/crates/arb-core/src/time.rs` の `clock_offset_tests`、`core/crates/arbd/src/clock_offset.rs` の試験、`t2b_mcp_share_audio_e2e` の `trigger_estimate`、`storage_integration` の `host_clock_anchor_is_written_to_the_manifest_only` | 実機・AVD でのホストとのずれ（#591 の約 1.7 秒）の照合、NTP の段階的な補正中の値、ホストの壁時計が保存とプローブの間に跳んだ場合の扱いは未検証 |
| TCB-25 | Verus（`rust_verify`）と同梱 Z3 4.16.0、固定した rustc 1.100.0、`vstd` の公理は健全である。`core/crates/arb-verified` の `verus!` 内の本体と仕様だけが検証対象で、`--no-cheating` が止めない抜け道（`verifier::external`、`exec_allows_no_decreases_clause`、`verus!` の外のコード、`verus_keep_ghost`／`verus_only` による Cargo と Verus の分岐、`external_*_specification`、`inline_air_stmt`、`unsafe`）は `pdd-check.py` が構文で禁じる | PDD Kit（`pdd-check.py`、`.github/workflows/pdd-verus.yml`）、ミューテーション非空虚 | `python3 core/scripts/pdd-check.py --self-test`（抜け道ごとの検出と、コメント・文字列の誤検出なし）、`--verify --mutations`（`docs/pdd/mutants/*.json` の全ミュータントが検証エラーで落ちる） | Verus と Z3 の健全性そのもの。`verus --version` と `vstd` の版は `core/scripts/verus-toolchain.json` で固定し、`pdd-check.py` が一致を検査する。`verus!` の外の `#[cfg(test)]` 試験は証明の対象外。Cargo が消去した後の機械語と検証した抽象の一致は rustc を信頼する |
| TCB-26 | リングの BTreeMap は各 ID の記述子を一意に持つ。BTreeSet の退避索引は閉じた未 pin の全 ID を一度ずつ持ち、(作成時刻, ID) 昇順に走査する。ロック中の各イテレータの next は証明上の列の先頭に対応し、参照側の安定ソートは TCB-13 に従う | REQ-04、K4、S2、G2 | ring_scale_a05.rs は pin 変更・外部ジャーナル編集・大量のチャンクで退避 ID と走査件数を検査する。pdd_g2_ring_crash_props.rs は再起動したストアを検査する | 比較器、標準コンテナ、記述子とジャーナルの対応、OS の測定と削除はカーネル外。[承認済みの意図](../pdd/INTENT-001-ring-budget-and-eviction.md) |
| TCB-27 | 保存・トリムの呼出側はレコードを正しい `RecMeta` に写し、窓の `boot_id` と時刻整列の boot の一致を `same_boot` にする。既存サイドカーを先に各列を入力順で 1 回ずつ渡し、判定に対応する元レコードを出力する | K1・K2・K24、[INTENT-002](../pdd/INTENT-002-time-selection-and-window-identity.md) | Kani の公開 API・スライス照合、G4、`trim_range.rs` の端点試験。実時間トリムで端末・受信のいずれかの端点が i64 に収まらなければ `InvalidParams`（RPC -32602）。選別器自体の分類・隔離判定と両軸共通の端点演算は Verus が検証する | フレーム表から窓を導く `WindowSpec::from_frame_indices`、タップの切り詰め・補間 `clip_tap`、共有ストリーム予算の引き渡し、時計観測は呼出側の責任。全フレーム指定でも確定ログをすべて含む保証はなく、P7 には同じ方針・boot と `spec_keeps_confirmed` が必要 |
| TCB-28 | `arb-media` の呼出側は検証済みの入口に正しい列を渡す。焼き込みは `BTreeSet` から昇順・OUT 未満の開始時刻を取り出して `overlay_schedule` に渡し、返った境界の隣接差を `u32` に変換する。再生の `frame_at_time_by` が渡す射影は同じ添字に同じ PTS を返す。トリムは `trim_timeline` が作った正規化済みの表と終端を `trim_intervals` に渡し、返った尺をそのまま `quantize_trim_durations` に渡す | K10・K13・K25、[INTENT-003](../pdd/INTENT-003-media-trim-and-quantize.md) | Kani の K10・K13・K25（本番と同じ入口を通す）、G3、`media_pipeline.rs` のバーコード・焼き込み試験、`arb-media/src/timeline.rs` の単体試験。整数の正規化・検索・交差・量子化・境界列は Verus が検証する | `time_to_fraction`・`fraction_to_time` の `f64`、`Vec` の確保失敗、標準ライブラリの `BTreeSet` と `try_from`、MP4 の直列化とコーデック、プレーヤーの `stts` 解釈は Verus の対象外。未整列の表での検索は標準の `partition_point` と同じ探索順になるだけで、意味は保証しない |
| TCB-29 | `f64` の `/`・`*`・`f64::min` は IEEE 754-2019 §4.3 の最近接偶数丸め（roundTiesToEven）に従い、丸めは単調である（`a ≤ b` なら `round(a) ≤ round(b)`）。したがって正の寸法 `d`・`f`（`u32` から誤差なく変換した値）と `0 ≤ x1 ≤ x2 ≤ d` について `(x1 / d) * f ≤ (x2 / d) * f` が成り立ち、`min(f − 1)` も順序を保つ。`map_touch_to_frame` の単調性は、必須集合が機械検証する範囲（2 の冪寸法での有限 `f64` 全域、非 2 冪の具体寸法 6 組での整数座標）の外では、この性質による | K6（`map_touch_to_frame` の単調性） | Kani の `k6_monotonic_x_any_f64_pow2_1024_to_512`、`k6_monotonic_y_any_f64_pow2_2048_to_1024`、`k6_monotonic_x_any_f64_pow2_1_to_1024`（2 の冪寸法、有限 `f64` 全域）と `k6_monotonic_{x,y}_integer_pixels_*` 6 本（非 2 冪寸法、整数座標）、Proptest `core/crates/arb-core/src/gesture.rs::tests::map_touch_to_frame_is_monotone`（寸法 `1..=16384`、両軸、表示範囲内の有限な `f64` 座標。Miri M2 でも実行） | 非 2 冪・記号寸法での非整数 `f64` 座標の単調性は機械証明していない（CBMC は記号 `f64` 除算を 10 分で解けず、`f64` は Verus の対象外）。対応ターゲットの `f64` 演算が IEEE 754 に適合すること（x87 の拡張精度や fast-math を使わない Rust の既定）を信頼する。境界側（`Some` になる条件と出力範囲）は `k6_map_touch_to_frame_bounds_and_domain` が NaN・±∞ を含む任意の `f64` で検証済み |
| TCB-30 | `avcc_sample_to_annexb` は出力をクリアし、選択した SPS/PPS と、走査が返した各 NAL に 4 バイトの開始コードを付ける。`Vec::extend_from_slice` は渡したスライスの長さだけ追加するため、出力長は前置部の長さ + Σ(4 + NAL 長) | K9 AVCC | 必須 Kani `k9_avcc_nal_walk_in_bounds_and_nonempty` が 0〜10 バイトの記号入力で非空・走査量・無効な長さ幅を検査。M2 proptest/Miri は 4 バイト幅の Omit で出力長 ≤ 入力長、無効幅で各 1 バイトの SPS/PPS を含めても ≤ 10 を実際の組み立てで検査。G3 と `media_pipeline` で実 MP4 を確認 | Kani は返されたスライスの内容とコピーを記号実行しない。前置部は任意構成では可変長 |
| TCB-31 | tick 変換の各本番呼出は正の timescale を渡す。① `mp4.rs` の `last_presentation_duration_ns`（終了）、`parse_trak`（PTS・DTS・尺）は `parse_mdhd` が 0 を拒否。② `audio.rs` の `mux_aac_to_m4a`（尺）は ASC の正の表値または 7,350〜192,000 Hz の明示値との一致を確認。`sample_duration_ns`・`duration_ns`・`parse_audio_trak`（PTS・尺）・`trim_audio_m4a`（パケット終了・出力尺）は mdhd 由来。③ `audio_decode.rs` の `decode_audio_m4a_to_wav` は初期・復号後の両レートで 0 を拒否し、`inspect_wav_header` も 0 を拒否。④ `mux_av.rs` の `mux_share_mp4_for_span` は `plan_video` の 0 検査後、`verified_video_duration` は mdhd 検証後。⑤ `trim.rs` の `trim_video_time_range` は検証済み `quantize_trim_durations` の正の scale を使用（計 16 呼出式） | K9 tick、[INTENT-006](../pdd/INTENT-006-tick-conversion.md) | `ticks` が両変換の全域を正の timescale で検証。Kani の `k9_ticks_to_ns_exact_ts_1` は mp4 の両ラッパー経由で別の商の不等式と照合 | 入力の解析とデコーダ、全呼出経路の正の値の受け渡しは Verus の外。timescale 0 は変換の契約外 |

### S7 の Studio トリム状態機械

S7 はフレーム開始位置 0・2、終端 3、最小選択幅 1 の有限軸で、全ポインタ位置、再生ティック、ズーム、プレビューデコードの開始・遅延到着を全探索する。S7-1〜5 は再生位置と選択区間の独立、離した境界の保持、区間幅、プレビューの解放を検査する。S7-6 は再生位置の追従、離した境界の量子化、キャンセル時の解放漏れを個別に注入し、各反例の最終状態を検査する。

同じ遷移を 32 秒の VFR 軸（12〜22 秒は同一フレーム）で実行し、各ステップの時刻・描画座標・デコード結果の採否を [共有トレース](../specs/studio-trim-s7-traces.json) に固定する。Kotlin は本番の Studio コントローラ、選択リデューサ、描画座標変換で同じ操作を再生する。S7 の探索範囲は単一ポインタと直列デコーダで、実際のウィンドウイベントの配送、Skiko のラスタライズ、実機デコードの遅延は IDE 受け入れで確認する。実時間区間の永続化、再読込、再生ループ、映像・音声・ログ・入力の書き出しは実デーモンおよび Studio の統合試験で検証する。

端末選択では arbd の `select_live_target` と tray が `arb_core::device::selectable_online_serials` を直接使う。Rust 側の二重実装についての公理は不要になった。

## 5. Sara 互換性

この文書は `docs/` 配下にあるが、Sara のトレーサビリティ項目（front matter）を持たない説明文書であり、`sara check --strict` の検査対象項目を増減しない。

### 停止・再開時の同一性と証跡尺

ホストの連続時計と端末が報告する boot ID を同一性判定に使う。端末のフォールバック UUID が再接続ごとに変わった場合は、前回との同一性を証明できないため、別の保存範囲として扱う。ホスト起動を跨ぐ未退避リングにも同じ時間軸を仮定しない。静止画面で新しい VFR サンプルが来ない期間や、容量上限で回転したチャンクの映像は再構築できない。実機での上限・入力イベント・MP4 測定値の照合は実機受入で行う。

K16 は macOS arm64 の Kani で 1/1 成功、cover は 3/3 到達。全保存段階と I/O 原因に対する推奨操作を証明する。S2 は事前検査・容量予算による拒否、救出での pin 解放、一時障害後の再試行を検査する。実際の書き込み権限と OS のエラー分類は事前検査のファイル試験で確認する。
