# Android Replay Buffer の全体地図と仕様索引

変更前に、① 状態の所有者と守る条件を選ぶ → ② 変更影響表で他層と証明を辿る → ③ 症状の前提と実装を突き合わせる。仕様の基準は Item #17 と Item #18 の全段階を含む [develop の e428b638](https://github.com/shinma06/android-replay-buffer/commit/e428b638c690fe35f447fb1ba4477bd92a6b36d4)。

<a id="ownership"></a>

## 責務所有権と層をまたぐ不変条件

| 領域 | 正本（書き手・判定元） | 混同を防ぐ境界 | 守る条件 | 現行の検査・証明の境界 |
| --- | --- | --- | --- | --- |
| 録画・リング | `arbd` が取得世代を所有し、`arb-storage` がチャンクと pin を管理。退避計画・台帳・pin 予算の判定は `arb-verified::ring` | 設定の録画意図／接続中の取得、プロジェクト窓／共有の子 | 旧世代の遅延通知は新世代を変えない。停止・再開の引継ぎは同じ serial・boot・保持窓内。pin 中は追い出さない | Verus の [INTENT-001](../pdd/INTENT-001-ring-budget-and-eviction.md)（任意長）、K4・K5、S1〜S3・S3b、クラッシュ時の S5 と永続 ID の仮定 TCB-16、クラッシュ前後の窓 K20 と待機中の pin 回復 G5 |
| 被覆台帳 | `arbd` の `CapturePipeline` が `arb-core::coverage` の台帳を所有し、保存ジョブのパラメータに区間を永続化 | フレーム・ログ行の出現幅／ストリームが動いていた被覆、静止／切断 | 映像はフレームで開始し、ビーコンが途絶前に続く間だけ静止として延長。ギャップ・切断・停止・boot 変化・映像セッション再生成・世代交代で閉じ、古い世代は延長しない。引き継ぎは 1 本の被覆区間が窓前の最終フレームから `W0` までを含むときだけ。撮影時刻は書き換えず `video.carried_in` に記録 | Verus [INTENT-009](../pdd/INTENT-009-stream-coverage.md)、K14、G3、保存の端から端までの試験（`capture_coverage_tests.rs`）、共有表 `capture_evidence_rows` |
| 時計・窓 | `arb-core::time` と `selection`（選別・保存窓・ドレインの判定は `arb-verified::select`）、端末ビーコン／ホスト時計 | 壁時計／経過時間、確定／不確実、保存の閉区間／実時間トリムの半開区間 | 同一 boot の Anchored は誤差区間の交差（実時間窓の記録選別は中心も窓内）、Bounded は窓への完全包含で採用。部分交差する Bounded は不確実。未同期を確定列へ混ぜない。端末時計とホスト時計のずれ（`device_clock_offset`）は開示だけで、時刻を補正しない。ホスト時計の組は `manifest.json` に置き `clock_anchors` 表の種類を増やさない | Verus [INTENT-002](../pdd/INTENT-002-time-selection-and-window-identity.md)（全入力・任意件数）、K1〜K3・K22・K24、G4、Miri M2、TCB-24・TCB-27 |
| 映像のコミット | `arbd` の `mux_selected_video` が書き出すフレーム列、`arb-verified::video_commit` の判定（`arb-core::video_commit` は型の変換だけ）、`arb-storage` の確定前検査 | 窓内で選んだフレーム／`video.mp4` に書いたフレーム、先頭が欠けた `partial`／映像なしの `absent` | IDR がリングから失われた先頭の P フレームは最初の IDR まで破棄し、残りを `partial` で書く。復号できる IDR がなければ `absent`・0 枚・`frames` 0 行・`video.mp4` なし。`video.mp4` のない映像宣言、`frames` 行数と `frame_count` の不一致は確定させない | Verus の [INTENT-001](../pdd/INTENT-001-ring-budget-and-eviction.md)（任意長）、K15、保存の端から端までの試験（`capture_coverage_tests.rs` の W3B 再現 A・B）、`video_commit_properties.rs`、ストレージの確定前検査 |
| 保存物・GC | `arb-storage` の確定 manifest と外部カタログ、公開は `arbd` | WORM 本体／編集・リース・退避、媒体切断／恒久欠損 | 実体削除には管理内・現行形式・退避済み・猶予条件・リース 0・対象ジョブ 0・同一性が必要。登録解除は実体に触れない | K5、S2、G1・G2、RS-4、KON-7、TCB-03・TCB-04 |
| IDE アイコン | 操作の意味ごとの `ArbIcons` | Swing の Icon／Jewel の IconKey／XML の静的フィールド | 同じ操作は全画面で同じアイコンを使い、デザイン変更は正本 1 箇所に集約する | アイコン構造テスト・XML の解決試験 |
| Studio・再生 | `PlaybackController` の時計、選択リデューサの Selection、`ArbStudioController` の TrimPreview。時刻の正規化とフレーム検索の整数規則は `arb-verified::timeline`（`arb-media::timeline` は再輸出と `f64` の描画座標だけ） | 再生位置／範囲／一時的な境界画像 | 範囲編集は再生位置を動かさず、tick は選択を動かさない。リリースした ns を保持し、中断でプレビューを解放。再生中の編集は次の開始に適用 | Verus の [INTENT-003](../pdd/INTENT-003-media-trim-and-quantize.md)（任意長の K10）、K8・K10・K12、S6・S7 と Kotlin リプレイ、Miri M1（SHM） |
| Studio・ログタイムライン | `arbd` の WORM バンドル読取キャッシュ（`OpenedBundleCache`）と `arb-storage` の索引走査、`client-core` の追従状態・非排他 4 層分類・検索索引、`ide-plugin` の漸進ストリーミング・Compose 表示・非同期 PSI ソース遷移 | 再生位置行／選択行、表示層の切替／保存済み全行、録画欠落／表示上限 | 表示上限・切捨バナーを持たず保存済み全行を閲覧でき、録画完全性表示を維持。手動スクロールで動画を変えず自動引き戻ししない。`Space` はテキスト入力中とジェスチャ抑止中を除き全領域で再生／停止一貫。4 層は非排他のトグル（各行は 1 層に分類）で、対象アプリ 0 件時は `OS` を自動表示し、層切替時は視線アンカーを保持。WORM キャッシュ（最大 8 件）は manifest／timeline のサイズ・更新時刻の変化で自動失効し、ディレクトリの削除・改名も検知して開いたファイルを手放す。未使用 30 秒を超えた項目は 10 秒周期のバックグラウンドリーパーが次の要求を待たずに解放し、`bundle.close`・`bundle.trash`・`bundle.forget` は該当バンドルを即時に解放、`bundle.gc` は実行の前に全項目を解放して実行中はキャッシュを空に保つ（その間の照会は非キャッシュ読取で応答し、再充填しない）。パッケージ絞込の全量走査は共有接続を占有せず一時接続で読む。以上で Windows の削除・改名を妨げない。旧 schema 3/4 の読み取り専用互換と応答契約を変えない | `arb-storage` のカバーリング索引試験、`arbd` の規模・キャッシュ失効・解放試験（`core/crates/arbd/tests/opened_bundle_cache_scale.rs`: 周期リーパー・消失検知・GC 停止ガード・close／trash／forget／gc の実デーモン経路）、KON-1〜7、MCP スキーマ検査 |
| 書き出し | `arbd::media_engine` と `inspect_export` が RPC 別に生成・公開。実時間トリムの区間・tick 量子化・timescale の引き上げ・焼き込みトラックの境界は `arb-verified::timeline` | Studio の完全バンドル／CLI・MCP の単独 MP4 | 同じ `[IN, OUT)` を映像・音声・ログ・入力に適用。Studio の共有動画は新規バンドル内、単独共有の既定ではカタログ増分 0 | Verus の [INTENT-003](../pdd/INTENT-003-media-trim-and-quantize.md)（任意長の K13・K25）と呼出側の前提 TCB-28、K9・K13、G3、S4、四ストリーム統合試験、Miri M2（MP4 パーサ） |
| 音声・端末 API | `arb-core::audio_policy` と音声方針表、端末の AAC ハンドシェイク | 起動時の希望／観測結果、非対応 API／実行時失敗 | API 28〜32 は既定で音声なし。33〜37 を含む 33 以上は端末出力を維持して試行。互換方式は 30 以上で明示選択。方式の自動切替なし | K11、G8、S3、KON-6、TCB-17 |
| 入力・描画 | 端末 getevent、`arbd` の軸校正、保存座標の読取投影 | 注入操作／観測、端末軸／画面ピクセル、オーバーレイ／焼き込み | 校正済み軸と既知寸法では範囲外を端に制限。概要・クロップ・Studio・焼き込みは同じ位置。応答は端末ピクセル（`x_display`）と映像ピクセル（`x_video`）を名前で分け、概要と調査の映像ピクセルは一致する。クロップ矩形はメタデータと描画で同じ純関数。確定済み入力は書き換えない | K6・K7・K21、軸・読取の回帰、G3、TCB-08、注入要求の K17・TCB-22 |
| RPC・CLI・MCP | `arbd` のディスパッチと構造化結果、MCP ツール表と交渉版（`version.rs` の能力述語）、MCP の応答投影（`mcp/project`） | デーモン業務エラー／伝送断、RPC 名／公開ツール名、デーモン RPC の形／MCP の投影 | 同一要求は同じ結果。MCP は人間と同じ `arbd` を共有するので非干渉の 10 ツールだけを公開し、録画制御・端末選択・設定変更・バンドルの削除と整理・保存ジョブの操作を持たない（撤去した名前は `-32602` で人間側の入口を案内、全ツール `destructiveHint: false`）。4 版とも 10 ツールを 1 応答（13,800 バイト以下、`outputSchema` は `arb://schemas/{tool}` で個別取得）で列挙し、軽量既定（`fields: compact`・`include_image: false`）、別名の同値併用許容・異値の全キー details、本文の resource_links を共有。`arb_query_logs` は MCP だけ `limit` 1〜500 と本文 48 KB の分割で、cursor で辿ると全行がちょうど 1 回ずつ返る。GC・forget（IDE・CLI）は全非空区分と件数、保存成功は共有判定から投影。保存して調査と概要は同じ条件で同じエラー集約と同じ `detail` 投影。ノイズ候補・軽量行・ローカル時刻は行を減らさない。既定の `detail: "full"` と `exclude_noise_candidates: false` は証跡の行を落とさず、行を減らすのは明示指定の `detail: "summary"`（同じ項目名のまま一覧を最新側で切り詰め、`summary_truncation` で件数を明示）と `exclude_noise_candidates: true`（候補タグを `applied_exclude_tags` で明示し、F 行・クラッシュ元のタグは除外しない）だけ。`package` はエラー集約・ノイズ候補だけを絞り、クラッシュ・プロセス終了・画面・タップ・アプリログは全行に注釈を付け、どこにも現れなければ `package_not_seen` を返す。ログのリソースは同じ変数の `arb_query_logs` と同じ行を返す。一覧は `(created_at_utc, bundle_id)` 降順のカーソルで全行を 1 回ずつ返し、デーモンの全件一覧は変えない。表示 `path` だけ拡張長プレフィックスを外し、インライン画像は既定 JPEG（長辺 1,024 px）。2025-06-18 以降は本体を `structuredContent` に 1 回だけ載せ `content[0].text` は英語の 1 行要約、旧 2 版は完全な JSON テキスト。MCP の表示文（説明・指示・プロンプト・エラー・警告）は構造化コードから英語へ投影し、IDE・CLI の日本語表示とは独立 | RS-1〜6、KON-1〜7、実 stdio・スキーマ検査、ノイズ候補・別名組・48 KB 分割・package 注釈の proptest、TCB-19・TCB-21 |

<a id="impact"></a>

## 変更影響マトリクス

| 変更の入口 | 同時に読む SPEC | 他層へ辿る順序と回帰の観測点 | 対応する証明・試験 |
| --- | --- | --- | --- |
| 録画開始・停止、リング上限、親終了 | 01・02・05・06・07 | device-agent → `live_adb.rs`・`capture.rs` → ring／catalog → CLI・MCP・IDE 状態。再接続・保存中に端末や pin を失わないか。明示 serial の開始は失敗時に設定・取得要求・世代を変えず、接続予約を黙って上書きしないか | K4・K5、S1〜S3・S3b・S5、G2・G5、共有表 `capture_intent_rows` |
| 保存先・失敗ジョブの救出 | 02・06 | 出力先の事前検査 → 捕捉ロック下の pin 予算 → catalog の失敗分類・救出済みフラグ → RPC・CLI・IDE の復旧操作（MCP は `arb_status.save.failed_jobs` で件数と復旧先を示すだけ） | K5・K16、S2、SV-08、実 IPC・4 版の stdio 試験 |
| アンカー、ドレイン、ログ検索・概要 | 02・03・05・06・07 | 端末統計 → wire → 選別・保存 → `arb-storage` 索引・`arbd` WORM 読取キャッシュ → RPC → CLI／MCP・Studio。スリープ、チャンク破損、静止中の同じログで所属・欠落数・表示フレームを比較。端末時計のずれは状態・manifest・概要で同じ規則（ライブ・`host_clock_anchor`・`trigger_estimate`）を使い、タップとログの `offset_ms` は複数 boot でも同じ原点。WORM キャッシュ経由と直接読取で全応答フィールドが一致し、ファイル変更で失効するか | Verus INTENT-002、K1〜K3・K10・K22、S3、G4・G6、操作結果表、ログ検索・規模・キャッシュ失効・解放試験（`opened_bundle_cache_scale.rs`） |
| Studio ログタイムライン（同期・層・検索・ソース遷移） | 02・03・05・06 | `arb-storage`・`arbd` のページ読取 → `client-core` の追従状態・4 層分類・検索・クエリ抽出 → `ArbStudioController`／`ArbStudioContent`／`SourceJumpResolver`。上限撤廃後の全量閲覧、`FOLLOWING`/`DETACHED_READING` 遷移、`Space` 一貫性、層切替アンカー保持、Dumb mode 安全性、KON-1〜7 と `ArbBrandingGuardTest` を照合 | `arb-storage` 索引試験、`arbd` 実フレーム付きキャッシュ試験、KON-1〜7、ArbBrandingGuardTest |
| 被覆台帳・引き継ぎ・保存の警告 | 02・03・06・07 | ビーコン・フレーム・ログ・ギャップ → `capture.rs` の台帳 → ジョブパラメータ → 選別・MP4 の末尾長 → `display_frames` → RPC・CLI／MCP・IDE。静止・切断・録画開始直後・両端に行がない保存で、`carried_in`・各被覆時間・警告の 1 対 1 を比較 | K14、G3、`capture_evidence_rows`、MCP 実 stdio、`PddContractTablesTest` |
| クラッシュ詳細・プロセス終了・`package` 注釈 | 02・06・07 | 保存ログ（`AndroidRuntime`・`ActivityManager`・lmkd・events の UID）→ `arb-core::analytics` の読取時導出 → `timeline.overview` の注釈・警告 → `arb_timeline_overview`・`arb_save_and_inspect`。既存 WORM バンドル、偽装 UID、am_crash だけのクラッシュ、存在しないパッケージで、行数・順序・`package_not_seen` を比較 | K18、G9、`crash-detail-table.json`、実 stdio・スキーマ検査、TCB-23 |
| 映像の選別・MP4 化・バンドル確定 | 02・03・06 | リング回収 → `select_video`（preroll・引き継ぎ）→ `mux_selected_video` → `arb-storage` の確定前検査 → `frames`・manifest → 映像ツール・保存結果。先頭の IDR が失われた保存で、`video.mp4`・`frame_count`・`frames` 行数・MP4 サンプル数・`video_coverage_ms` が一致するか | K15、W3B 再現 A・B、`video_commit_properties.rs` |
| カタログ・リース・ゴミ箱・再試行 | 01・02・05・06 | catalog／bundle_io → `arbd` → CLI／MCP・IDE。切断・パス置換・閲覧中に実体を保護し、全結果区分を表示するか | K5、S2、G1、RS-4、KON-7、操作結果表 |
| 操作アイコンの追加・変更 | 05 | `ArbIcons` → Tool Window・Studio・設定・Running Devices・メニュー・通知。同じ操作の全入口と XML 宣言を照合 | アイコン構造テスト |
| トリム・シーク・ループ | 02・03・05・06 | Kotlin の三状態・時計 → edit／export → `trim_range.rs` → 映像・音声・ログ・入力。静止中に両端を置き、再読込・ループ・Studio 同梱と MCP 単独出力を比較 | Verus INTENT-002（実時間トリムの閉区間）・INTENT-003（区間の交差と量子化）、K10・K13、S6・S7、G3、PlaybackControllerTest、四ストリーム統合試験 |
| 書き出し形式・共有ファイル名 | 02・03・05・06 | Studio のエディタ／CLI／MCP → `export.trim` または `export.share_mp4` → 公開・登録。元の WORM、共有動画の場所、追加カタログ行数を確認。フレーム PNG は `save.screenshot` と保存先を共有し、既存ファイルを保護する | S2・S4、Verus INTENT-003、K13・K25、G3、実 stdio スキーマ検査 |
| Android API 下限・音声方式 | 03・05・07 | 方針表 → arb-core → arb-adb／scrcpy 引数 → arbd の実状態 → Studio／CLI／MCP。API 32・33、取得失敗、明示互換時の消音を比較 | K11、G8、S3、KON-6、端末スモーク |
| 軸校正・ジェスチャー・焼き込み | 02・03・05・07 | device-agent → touch_calibration → bundle_io → 概要／クロップ・Studio・共有動画。旧記録の読取、軸端、静止フレーム内の操作を照合 | Verus INTENT-003（焼き込みトラックの境界）、K6・K7・K13・K25、G3、ストレージ読取・メディア統合試験 |
| RPC・MCP の引数・エラー・表示名 | 01・03・04・05・06 | ディスパッチ → CLI／MCP 契約表・4 版 → Kotlin IPC・表示。新旧版と未知引数、未検出の対象別分類、タップ範囲外の件数・上限・案内、失敗後の接続を照合 | RS-5・RS-6、KON-5〜7、共有表、実 stdio、ArbBrandingGuardTest |
| MCP の応答形・既定値・時刻表記 | 03・06 | `mcp-tools-table.json` → `catalog.rs`・`version.rs` → `mcp/project` → `english.rs`（英語投影）・`summary.rs`（1 行要約）→ 4 版の `tools/list` と実応答。デーモンの追加項目は IDE・CLI の既存 DTO を壊さないか、概要と保存して調査のエラー集約・推薦が一致するか、`tools/list` の大きさ、新 2 版の応答が旧版の 1.15 倍以内か、MCP 表層に日本語が残らないかを照合 | 実 stdio（4 版）、`every_revision_is_english_and_new_revisions_carry_the_body_once`、スキーマ検査、投影の単体・proptest、`tools_list_frame_fits_the_budget_on_every_version`、一覧カーソル・`display_path` の proptest、JPEG タイル寸法 K23 と独立デコーダでの往復試験 |

<a id="evidence"></a>

## 対応する仕様と PDD 証明

上表の番号から仕様を開き、変更する命題をコードと照合する。共有値を変える場合は先に契約表・トレース・反例を更新する。OS、コーデック、実機や IDE の前提は TCB 台帳で確認する。

| 仕様 | 問い合わせの入口 |
| --- | --- |
| [SPEC-01](SPEC-01-architecture.md) | 誰がデータを書き、IDE を閉じると何が止まるか |
| [SPEC-02](SPEC-02-time-selection-bundle.md) | どの秒・端末の記録が入り、何を物理削除できるか |
| [SPEC-03](SPEC-03-protocol-media.md) | どの RPC を使い、何を映像の時刻・フレームとするか |
| [SPEC-04](SPEC-04-testing-and-harness.md) | その証明・試験でどこまで合格と言えるか |
| [SPEC-05](SPEC-05-ide-studio-ux.md) | IDE、Running Devices、ビューアで何が見えるべきか |
| [SPEC-06](SPEC-06-mcp-cli-contracts.md) | MCP と CLI でどの入力・結果・失敗を扱うか |
| [SPEC-07](SPEC-07-device-capture-audio-input.md) | どの端末・音声・タッチ・ログを観測できるか |

| 正本・台帳 | 照合するデータ |
| --- | --- |
| [音声方針](audio-policy-table.json) | API・方式・端末側の結果から起動引数、状態、原因、表示分類を引く |
| [注入要求](injected-command-table.json) | adbd の UID、コマンド解析、未解析件数。K17・TCB-22 |
| [端末選択](device-selection-policy-table.json) | serial の検証、開始・停止時の録画意図と端末の永続化（明示 serial は接続後に確定、CI-01〜09）、再起動後の候補選択（S3・S3b） |
| [操作結果](ui-feedback-contract-table.json) | GC・登録解除・保存・実体状態・RPC エラー等の期待値 |
| [調査・書き出しの警告](ui-feedback-contract-table.json) | `silent_success_rows` を RPC・CLI・MCP・IDE で照合。K19 がコンタクトシートの両端・重要フレーム・除外集合を検証 |
| [MCP ツール](mcp-tools-table.json) | 公開する非干渉 10 ツールの別名（全組 `allowEqual`）・排他・入力・出力型・注釈・タスク対応 |
| [再生トレース](playback-s6-traces.json) | S6 の時計、遅延応答、再取得、タブの解放 |
| [トリムトレース](studio-trim-s7-traces.json) | S7 の三状態・確定境界・中断・遅延応答。Kotlin 本番と 22 ケース・122 ステップを共有 |
| [スキーマ検査](../../core/scripts/check-mcp-trim-schema.py)・[表示名ガード](../../ide-plugin/src/test/kotlin/io/github/shinma06/arb/ide/ArbBrandingGuardTest.kt) | 交渉版別の 10 ツール・撤去名の拒否と実書き出し、IDE と仕様書の表示名 |
| [クラッシュ詳細・プロセス終了](crash-detail-table.json) | 固定ログ列から `stack_top`・`first_app_frame`・`caused_by` と `process_events`（偽装 UID 10xxx の拒否、複数プロセスを含む force-stop の統合、クラッシュ・kill 直後の has died の抑止、ANR 後の死亡の保持）を引く。K18・G9・TCB-23 |
| [TCB 公理台帳](../proofs/tcb-axioms.md) | K1〜K25、S1〜S7、G1〜G9、M1〜M2、構造ガードと実機・外部実装への依存 |

## 症状から判定する

| 観測した症状 | 判定 | 前提と境界 | 詳細 |
| --- | --- | --- | --- |
| 初期設定でトレイアイコンが見えない | 仕様 | トレイ初期 OFF。IDE での録画は独立する。 | [SPEC-01](SPEC-01-architecture.md) |
| 同じ IDE の二窓のうち一窓を閉じたら録画も終了 | バグ | アプリケーションが生きている限り共有の子は維持する。 | [SPEC-01](SPEC-01-architecture.md) |
| 親付きデーモンが IDE の強制終了後も常駐し続ける | バグ | 対応版の子は stdin EOF で終了する。CLI 単体起動はこの条件の外。 | [SPEC-01](SPEC-01-architecture.md) |
| CLI を終了しても単体デーモンが残る | 仕様 | 親付きフラグを付けていない単体デーモンは常駐できる。 | [SPEC-01](SPEC-01-architecture.md) |
| 停止→再開で停止前の証跡が全部消えた | 条件付きバグ | 同じ serial・boot_id で窓と保持予算内なら失われてはならない。別端末・別 boot・期限外は対象外。 | [SPEC-02](SPEC-02-time-selection-bundle.md) |
| 60 秒を要求、映像尺がちょうど 59 秒で `video_shortfall=false` | 仕様 | 58,999 ms なら true。ログは被覆時間 `log_coverage_ms` で独立に評価し、`window_shortfall` は両者の論理和。 | [SPEC-02](SPEC-02-time-selection-bundle.md) |
| 長時間録画後の保存で `video.mp4` がないのに `streams.video` が `partial`・`frame_count > 0` | バグ | 先頭の IDR がリングから失われた P フレームは破棄して残りを `partial` で書く。復号できる IDR がなければ `absent`・0 枚で確定し、映像ツールは `NO_VIDEO` を返す。 | [SPEC-02](SPEC-02-time-selection-bundle.md) |
| 30 秒静止した画面の 30 秒保存が映像 0 フレーム | バグ | 窓前の最終フレームから `W0` まで映像被覆が続けば、引き継ぎフレーム 1 枚を窓全体で保持する。 | [SPEC-02](SPEC-02-time-selection-bundle.md) |
| 切断後の時間も同じ静止画として保存された | バグ | 被覆が切れたら引き継がず、被覆の終端で打ち切り `video_shortfall` を立てる。 | [SPEC-02](SPEC-02-time-selection-bundle.md) |
| 健全な 30 秒保存で実ログ尺 28,999 ms、`log_shortfall` は false | 仕様 | 行の幅ではなく logcat の被覆で判定する。録画開始直後や切断があれば true。 | [SPEC-02](SPEC-02-time-selection-bundle.md) |
| `warning_codes` と `warnings` の件数が違う | バグ | 両方とも `warning_details` を同じ順序で射影する。 | [SPEC-02](SPEC-02-time-selection-bundle.md) |
| ログ単体にログが 1 件あるが実ログ尺は 0 | 仕様 | 同一 boot の確定ログの最大−最小時刻で測る。 | [SPEC-02](SPEC-02-time-selection-bundle.md) |
| 時刻不明ログが映像と同時刻の確定行として並ぶ | バグ | 同期できない証跡は隔離する。 | [SPEC-02](SPEC-02-time-selection-bundle.md) |
| ゴミ箱に入れた直後の通常 GC で消えない | 仕様 | 既定の猶予は最終退避から 24 時間。 | [SPEC-02](SPEC-02-time-selection-bundle.md) |
| 「ゴミ箱を空にする」が閲覧リース中のバンドルを消す | バグ | 猶予期間を省いてもリースとジョブは保護する。 | [SPEC-02](SPEC-02-time-selection-bundle.md) |
| 管理ルートは存在し、その下の親を移動したら missing | 仕様 | 管理ディレクトリ配下の欠損と判定できる。 | [SPEC-02](SPEC-02-time-selection-bundle.md) |
| 外部媒体の切断中に一括 forget が行を消した | バグ | 親の可用性不明は storage_unavailable。再接続可能な行を維持する。 | [SPEC-02](SPEC-02-time-selection-bundle.md) |
| 保存先の容量不足で再試行時の pin が消えた | バグ | FailedRetryable は保持し出力先を変えて再試行できる。 | [SPEC-02](SPEC-02-time-selection-bundle.md) |
| 旧保存形式 schema 3/4 を開いたら元ファイルが更新された | バグ | 閲覧・再生・新規書き出しは元フォルダを変更しない。 | [SPEC-02](SPEC-02-time-selection-bundle.md) |
| 不正引数で操作に失敗したが接続表示は維持 | 仕様 | -32602 は業務エラー。対して -32601 は旧デーモン扱い。 | [SPEC-03](SPEC-03-protocol-media.md) |
| 静止時間が長いほどシークバーとログ位置がずれる | バグ | 実 PTS が揃う範囲では共通のメディア時間を使う。 | [SPEC-03](SPEC-03-protocol-media.md) |
| 同じファイルサイズの別動画なのに古いサムネイルが出る | バグ | フィルムストリップは元動画の SHA-256 も照合する。 | [SPEC-03](SPEC-03-protocol-media.md) |
| CLI／MCP の単独 MP4 でトリム済み行も増えた | 条件付きバグ | `keep_bundle=true` の明示時のみ登録。時刻・フレーム範囲を指定しただけでは登録しない。 | [SPEC-03](SPEC-03-protocol-media.md) |
| S5 の検査成功を理由に実機再起動後の重複排除も合格と報告 | 判定誤り | S5 と合成ログの再配信試験は、実機 logd の同一性と物理電源断を検証しない（TCB-16）。 | [SPEC-04](SPEC-04-testing-and-harness.md) |
| PR の 4 チェックだけで全 OS の IDE 配布受け入れを完了扱い | 判定誤り | 実 GUI・配布物・オーナー承認等は別ゲート。 | [SPEC-04](SPEC-04-testing-and-harness.md) |
| 切断した端末を待っていて ON・待機中になる | 仕様 | 取得意図が有効。録画中の表示は接続・取得を確認したとき。 | [SPEC-05](SPEC-05-ide-studio-ux.md) |
| 音声の長い詳細を開くと同じ内容なのにポーリングごとに閉じる | バグ | 同じバナーなら展開を維持する。 | [SPEC-05](SPEC-05-ide-studio-ux.md) |
| 長文バナーの左アクセント線が本文の途中で切れる | バグ | 展開後も本文の高さに追従する。 | [SPEC-05](SPEC-05-ide-studio-ux.md) |
| 検索欄に O と打つと OUT が動く | バグ | 検索入力中はショートカットから保護する。 | [SPEC-05](SPEC-05-ide-studio-ux.md) |
| Studio のログ一覧が固定行数で切り捨てられ、後半のログが見えない | バグ | ログタイムラインに表示上限や切捨バナーを持たない。保存済み全行を漸進的に閲覧できる。 | [SPEC-05](SPEC-05-ide-studio-ux.md) |
| 再生中にログ一覧を手動スクロールしてもすぐ現在時刻へ引き戻される | バグ | 手動スクロールは `DETACHED_READING` へ遷移し、動画時刻を変えず復帰操作まで引き戻さない。 | [SPEC-05](SPEC-05-ide-studio-ux.md) |
| 検索操作やログ行クリックのあとで `Space` を押しても再生／停止にならない | バグ | テキスト入力中とジェスチャ／トリムプレビュー抑止中を除き、ログエリアを含む Studio 全領域で `Space` は再生／停止に統一する。 | [SPEC-05](SPEC-05-ide-studio-ux.md) |
| ログタイムラインで対象アプリ行が 0 件なのに空画面のままになる | バグ | 対象アプリ 0 件のバンドルでは `OS` 等を自動で初期表示し空画面にしない。 | [SPEC-05](SPEC-05-ide-studio-ux.md) |
| トリムハンドルに再生位置が追従、または離すと端が跳ね戻る | バグ | 停止中の時計は不動。静止中のサブフレーム時刻でも制限後の ns を保持する。 | [SPEC-05](SPEC-05-ide-studio-ux.md) |
| トリム成功でビューアが閉じず完了バナーが残る | 仕様 | 同じ範囲の未書き出しガードを解除し、その場で結果を確認できる。 | [SPEC-05](SPEC-05-ide-studio-ux.md) |
| 焼き込みを OFF にしたら次の書き出しでも OFF | 仕様 | 初期 ON、変更後は IDE の前回設定を使う。 | [SPEC-05](SPEC-05-ide-studio-ux.md) |
| ログ検索が既定で 100 件で終わった | 仕様 | MCP／CLI は続きのカーソルを返す。内部 RPC の既定は 10,000。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| 画像調査の既定応答に PNG 本体が入らない | 仕様 | 必要な画像を resource_link から読み取れる。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| `include_images: true` の画像が JPEG で縮小されている | 仕様（#586-G） | 既定は長辺 1,024 px・品質 80 の JPEG。無劣化は `image_format: "png"`。キャッシュ PNG・PNG 書き出し・スクリーンショットは PNG のまま。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| `arb_list_bundles` が 20 件で終わった | 仕様（#586-E） | `has_more` と `next_cursor` で続きを読む。カーソルを辿って行が欠落・重複すればバグ。IDE の全件一覧は変わらない。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| 退避・復元の応答に集計がない | 仕様（#586-F） | 既定は 4 項目。全項目は `verbose: true`。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| GC プレビューで消去または期限切れリースの変更が生じた | バグ | dry_run は読み取り専用。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| 非同期タスクをキャンセルしたのに受理済みの保存物が残った | 仕様 | 既に発行済みの副作用を巻き戻す契約はない。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| 2 台同時接続で録画先を自動選択しない | 仕様 | 未選択なら選択待ち。選択済みの端末がなければその端末を待つ。 | [SPEC-07](SPEC-07-device-capture-audio-input.md) |
| 未接続・typo の serial で開始した後、引数なしの開始や自動接続が存在しない端末を待ち続ける | バグ（#583） | 明示 serial は接続・取得開始後にだけ確定する。失敗は `DEVICE_NOT_FOUND` で設定を変えない。オフライン端末の予約は `config.update` の `device_serial`。 | [SPEC-07](SPEC-07-device-capture-audio-input.md) |
| 録画中に別の serial で開始すると `CONFLICT`、同じ serial なら `already_active` | 仕様 | 既存の録画と設定を守る。切り替えは停止してから開始する。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| API 33 実機の音声開始失敗に「音声非対応」と出た | バグ | 対応 API での失敗は実行時の原因を表示する。 | [SPEC-07](SPEC-07-device-capture-audio-input.md) |
| output_compat で端末スピーカーが消音 | 仕様 | 消音を伴う明示オプトイン方式。 | [SPEC-07](SPEC-07-device-capture-audio-input.md) |
| adb shell input tap が映像に反応してもタップ件数は 0 | 観測制約 | Framework 注入はカーネルの getevent に現れる保証がない。 | [SPEC-07](SPEC-07-device-capture-audio-input.md) |
| 注入操作だけのバンドルで `include_tap_marker` の画像が変わらない、`tap_crop` が 0 taps で失敗する | バグ（Round 8） | 注入の tap・swipe は `burn_taps` と同じ水色で描き、`drawn_injected_input_count` に数える。`tap_crop` は `injected_index` で選び、`tap_index` の失敗は `injected_index` を案内する。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| `arb_query_logs` に存在しない `package` を渡すと無警告の 0 件 | バグ（Round 8） | 概要と同じ判定で `package_not_seen` と `known_packages_sample` を返す。現れるパッケージの 0 件は警告しない。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| `resource_link` の URI を `resources/read` すると拒否される | バグ（Round 8） | どのリンクも同じセッションで読める。MP4 とディレクトリはリンクにせず本文のパスで返す。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| `initialize` 前の `tools/call` が `-32002` | 仕様（Round 8） | `initialize`（文字列の `protocolVersion` が必須）が成功するまでは `initialize`・`ping`・通知だけを受け付ける。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| ログのパッケージ名の大小文字だけが異なり一方が上書きされた | バグ | 出力相対パスは大小文字を区別しない FS でも衝突を避ける。 | [SPEC-07](SPEC-07-device-capture-audio-input.md) |
| Studio の「共有用 MP4」でトリムバンドルも登録された | 仕様 | 同じバンドル内に `share.mp4` または `share-taps.mp4` を同梱する。 | [SPEC-03](SPEC-03-protocol-media.md) |
| ハンドル操作中に Space・矢印・I／O が効かず、Escape で中断 | 仕様 | 入力欄以外のドラッグ・プレビュー中はキーを抑止する。中断後に古い境界画像が戻ればバグ。 | [SPEC-05](SPEC-05-ide-studio-ux.md) |
| 再生中に選択端を動かしても現在のループ端は同じ | 仕様 | 新しい区間を次の再生開始に適用する（T-3）。 | [SPEC-05](SPEC-05-ide-studio-ux.md) |
| 静止画の 15.5〜18 秒を選ぶと、焼き込みなしの出力が 2.5 秒・1 枚 | 仕様 | 元の 1 枚が区間全体を保持。範囲内の音声・ログ・入力も同じ原点を使う。 | [SPEC-03](SPEC-03-protocol-media.md) |
| 時刻指定に片端しかなく、フレーム指定もあるのに失敗 | 仕様 | 時刻対は両端必須。不正範囲の RPC は `-32602`。 | [SPEC-03](SPEC-03-protocol-media.md) |
| 保存して調査の `error_logs` と同じ条件の概要でエラーの集約・件数が違う | バグ | 4 版とも同じ `timeline.overview` を同じ条件で読む。続きは `continuation`、生行は `raw_query` の呼び出しで読む。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| `exclude_tags` 付きの保存して調査が返した `raw_query` を実行すると除外したタグが返る | バグ | `raw_query` は同じ `exclude_tags` を引き継ぎ、`arb_query_logs` は概要と同じ規則（完全一致・大小無視）で除外する。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| `noise_candidates` に出たタグのエラーが代表行や件数から消えた | バグ | 推薦は除外を適用しない。除外は `exclude_tags` の明示指定だけ。F 行・クラッシュのタグは推薦しない。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| 既定のログ検索に `alignment` や行ごとの `boot_id` がない | 仕様 | 全 4 版の既定は `fields: compact`。全項目は `fields: full`。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| 既定の応答に `timestamp_local` がない | 仕様 | ローカル時刻は `time_zone: host` の指定時だけ。既定は UTC のみでホストに依存しない。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| `time_zone: host` のログ行に `timestamp_utc` がない | 仕様（#591） | 数値オフセット付きの `timestamp_local` だけで UTC へ戻せる。行ごとに両方を重複させない。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| 概要のタップと調査のタップで座標が違う | 仕様（#591） | `x_display`（端末ピクセル）と `x_video`（映像ピクセル）を名前で区別する。同じタップの `x_video` が両ツールで違えばバグ。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| `include_images: false` の `tap_crop` が null | バグ（#591） | 描画しなくても `tap_crop_rect` で同じ矩形を返す。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| ARB の `timestamp_local` がホスト側ログより約 1.7 秒進んでいる | 仕様（#591） | 端末時計をホストの TZ で整形している。`device_clock_offset.offset_ms` を引いて照合する。時刻を自動補正すればバグ。 | [SPEC-02](SPEC-02-time-selection-bundle.md) |
| `arb_export_frame_png` が既存の PNG を置き換えた | バグ | 明示パスの衝突は `-32002`。`output_dir` は一意名。`overwrite` 引数はない。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| 概要に存在しない `package` を渡すと画面・クラッシュ・タップが全件返る | 仕様（#584） | 行は落とさず `matches_package`（タップは `foreground_package`）を付け、`package_filter` に適用範囲と一致件数を返す。どこにも現れなければ `warnings` に `package_not_seen` と `known_packages_sample`。無警告で素通りすればバグ。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| クラッシュにアプリのスタックがない、または force-stop・LMK・ANR が概要に出ない | バグ（#589） | 同じ PID の `AndroidRuntime` ブロックから `stack_top`・`first_app_frame`・`caused_by` を読取時に導く。ブロックがなければ null。system_server・lmkd の記録は `process_events`。アプリ UID の同名ログは採らない。 | [SPEC-07](SPEC-07-device-capture-audio-input.md) |
| 概要のエラー件数と代表行数が違う | 仕様 | フィルタ一致の生行総数とグループ数を区別し、代表行に回数・初回／最終オフセットを表示する。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| 同じ主ログで概要と検索の表示フレームが異なる | バグ | 同一 boot の ns 時刻・同一 VFR 表を使う。UTC の表示精度はミリ秒。 | [SPEC-03](SPEC-03-protocol-media.md) |
| ログに影響するチャンク破損後も欠落 0・完全と報告 | バグ | 行数不明は null。送信キューのフレーム欠落数もログ行数に換算しない。 | [SPEC-02](SPEC-02-time-selection-bundle.md) |
| 2025-06-18 以降の MCP のスクリーンショットにインライン画像がない | 仕様 | 既定は保存パスとメタデータ。旧 2 版の既定と異なり PNG 本体は明示指定する。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| MCP から録画の開始・停止、端末選択、設定変更、バンドルの削除・整理、保存ジョブの回復ができない | 仕様 | 人間とエージェントが同じ `arbd` を使うための非干渉境界。人間が Android Studio・`arb-tray`・`arb-cli` で操作し、撤去したツール名は `-32602` で入口を案内する。エージェントが人間の共有状態を変えられればバグ。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| Task 非対応ツール、または不正な taskId で引数エラー | 仕様 | ID の欠落・型違い・未知／期限切れには個別の理由を返す。 | [SPEC-06](SPEC-06-mcp-cli-contracts.md) |
| API 37 の軸外タップが画面端に出た | 仕様 | 端へクランプする。校正前の現行形式の記録も既知寸法なら読取時に補正する。 | [SPEC-07](SPEC-07-device-capture-audio-input.md) |

## 設計決定を遡る

| Entire Trail | 統合・照合のポイント |
| --- | --- |
| [#96](https://entire.com/gh/shinma06/-/trails/96) | Rust ワークスペース、時刻・WORM・メディアの基盤。Git 上の起点は `6fbbdbb0` |
| #97〜106 | AAC・共有映像、ログ単体とクラッシュ、Studio、MCP、配布、Compose/Jewel、複数端末と UI 配線。VER-12〜22 |
| #107〜116 | 旧実装の整理、Android 9、命名、スワイプ／Running Devices、保存・SHM・VFR 監査、実 AVD、develop 統合。[VER-32](../verifications/VER-32-develop-promotion.md) |
| #117〜124 | 配布ゲート、IDE 親紐付き、I/O 回復と IDE／端末修正、五層検証と拡張証明の実験。[VER-33](../verifications/VER-33-ide-parent-bound-lifecycle.md)・[VER-34](../verifications/VER-34-main-release-gate.md) |
| #125〜138 | 証明候補と昇格、再生固着、forget／即時 GC、通信障害、リングとログの規模、GC の同一性、IDE エラー表示と Kani 計測。GC の統合は #136／PR #540 |
| #139〜149 | 条件付き編集の提案、VFR と音声、共有表・GOP 予算の実験、方式選択、S6 と昇格。提案や実験だけでは本番保証にならない |
| #150〜153 | バナー、再開・保存証跡、ズーム・微調整、MCP 版交渉と 20 ツール。PR #553〜556 |
| [#154](https://entire.com/gh/shinma06/-/trails/154) | [PR #557](https://github.com/shinma06/android-replay-buffer/pull/557) で単独共有、ログ座標・UTC、品質サマリ・メモ・エラー集約、4 版の MCP 契約を統合 |
| [#155](https://entire.com/gh/shinma06/-/trails/155)・[#156](https://entire.com/gh/shinma06/-/trails/156) | Item #18。[メディアと K13](https://github.com/shinma06/android-replay-buffer/pull/558)、[Studio と S7](https://github.com/shinma06/android-replay-buffer/pull/560)、[実時間編集・四ストリームと書き出し](https://github.com/shinma06/android-replay-buffer/pull/561)を統合 |

各規範の根拠は対応する SPEC の実装リンク、[要件](../requirements)、[検証記録](../verifications)で確認できる。履歴の時点と基準版で値が異なる例は、実ファイルの拡張子（SPEC-07）、現行ツール数と過去 AVD 試験・通常 Kani 集合の本数（SPEC-04）で個別に示した。

保存先の事前検査・pin 予算・救出は [SPEC-02](SPEC-02-time-selection-bundle.md) に従う。失敗分類は arb-core（K16）、永続状態は catalog、表示は [共有契約表](ui-feedback-contract-table.json) が所有する。
