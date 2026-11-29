---
id: SPEC-06
type: spec
name: MCP stdio と CLI の公開契約
satisfies:
  - REQ-01
  - REQ-03
  - REQ-04
  - REQ-08
  - REQ-09
  - REQ-13
---

# SPEC-06 MCP stdio と CLI の公開契約

## バージョン交渉と結果 [実装済み]

`arb-cli mcp` は stdin／stdout の改行区切り JSON-RPC 2.0 サーバー。`initialize` で指定された `2024-11-05`、`2025-03-26`、`2025-06-18`、`2025-11-25` を返す。省略・未知版には `2025-11-25` を提示する。`2025-06-18` 以降のバッチ要求は `-32600`。応答と通知は stdout 上で行を混ぜてはならない。`initialize` の `instructions` は英語の箇条書き（約 1.1 KB）で、調査手順、軽量既定、版ごとの結果形と Task 対応、物理入力と注入要求の観測限界、画像・出力スキーマの取得、整理の確認手順を案内する。

`tools/list` は `initialize` で交渉した版に従い、全 21 ツールを 1 応答で返す（`nextCursor` なし）。一覧は `name`・`description`・`inputSchema`・`annotations`（2025-11-25 は `execution` も）だけを載せ、任意項目の `outputSchema` は 4 版とも載せない。1 応答は 4 版とも 30,000 バイト以下（英語化後の実測約 23.2 KB）を維持する。各ツールの完全な `outputSchema` は `resources/read` の `arb://schemas/{tool}`（`mimeType: application/schema+json`）で交渉版のものを取得でき、`completion/complete` は `tool` 名を前方一致で補完する。tools/list のツール名以外（未知名、`..`、区切り文字、呼び出し別名）は `-32602`。実行時の検証と契約試験はこの完全なスキーマ（`additionalProperties: false`）を使い、2025-06-18 以降の `structuredContent` は変わらない。入力・出力スキーマは自己完結した JSON Schema Draft 2020-12 で、参照先はそのスキーマ内にある。[4 版の実 stdio 検査](../../core/scripts/check-mcp-trim-schema.py)

公開ツールの `inputSchema`、成功型・エラー型から組み立てる `outputSchema`、`ToolAnnotations` は同じツール表に従う。版による既定値・受理範囲の違いは [`version.rs`](../../core/crates/arb-cli/src/mcp/version.rs) の能力述語だけが決め、ほかのファイルは版文字列を持たない。デーモン RPC の形は IDE・CLI と共通のまま保ち、MCP だけの整形（軽量行、画面の参照、任意のローカル時刻、続きの呼び出し）は [投影層](../../core/crates/arb-cli/src/mcp/project) の純関数が行う。投影は繰り返しを省くか派生項目を足すだけで、証跡の行を落とさない。`tools/call` の本体は版ごとに 1 回だけ送る。`structuredContent` 非対応の 2024-11-05・2025-03-26 は `content[0].text` に完全な JSON を入れ、`structuredContent` を付けない。2025-06-18・2025-11-25 は完全な本体を `structuredContent`（`arb://schemas/{tool}` に適合）にだけ載せ、`content[0].text` は JSON を繰り返さず、ツール名と本体から決まる英語の 1 行要約（240 バイト以下、例: `Timeline <id>: 90 frames, 1 crashes, ... See structuredContent.`）にする。`arb_gc_bundles`・`arb_forget_bundle` の要約は空でない全区分を件数付きで省略せずに並べる（480 バイト以下）。エラー（`isError: true`）の要約は `<error_code>: <message> Hint: <hint>`（480 バイト以下）。切り替えは [`version.rs`](../../core/crates/arb-cli/src/mcp/version.rs) の `concise_text_with_structured_content` だけが決め、要約は [`summary.rs`](../../core/crates/arb-cli/src/mcp/summary.rs) の純関数が作る。追加の画像・リンクは 2 番目以降の別の content ブロック。同じ要求の応答フレームは 2025-11-25 でも 2024-11-05 の 1.15 倍以内（実測 0.89〜1.11 倍）。`isError`、`error_code`、`rpc_code`、`message` を用いて操作失敗を報告する。CLI の構造化エラーと MCP は `kind`・`retryable` の判定と回復手順を共有し、二重退避 `ALREADY_TRASHED` と二重復元 `ALREADY_ACTIVE`、映像トラックのない入力 `NO_VIDEO` を識別する。CLI の JSON と MCP のエラー本体はデーモンの `error.data.details` を任意の `details` オブジェクトとして保持する。引数検証やメソッド未定義のプロトコル応答と、実行済みツールの失敗を区別する。ヒント（読み取り専用・破壊性・冪等性・外部作用）は各ツールの表の値を使う。[正本 JSON](mcp-tools-table.json)・[版別スキーマ生成](../../core/crates/arb-cli/src/mcp/catalog.rs)・[MCP Tools 原仕様](https://modelcontextprotocol.io/specification/2025-11-25/server/tools)

MCP は外部エージェント向けの独立した表層で、表示文はすべて簡潔な英語にする。対象は `initialize`（`serverInfo.description`・`instructions`）、`tools/list` の `description`・`annotations.title`・各引数の説明、`arb://schemas/{tool}` の説明、`prompts/list`・`prompts/get` の説明と手順、`resources/list`・`resources/templates/list` の名前と説明、プロトコル・リソース・ツールのエラーの `message`・`hint`、警告の `message`、GC の `hint` と進捗通知。デーモン・CLI・IDE の日本語表示は変えない。デーモン由来の文は [英語投影](../../core/crates/arb-cli/src/mcp/english.rs) が構造化コード（`error_code`・`details`・`warning.code`・不連続の `kind`）から英語へ射影し、日本語のままの文は MCP に出さない。件数・チャンク ID・下位エラーなどの引数を持つ文は既知の文型で引数ごと英訳し、未知の文は英語の一般文に元の ASCII の事実（数値・ID・OS エラー）を `[...]` で添えて診断情報を落とさない。端末ログ本文・`memo`／`note`・パス・パッケージ名・エラーの `details` など記録や入力に由来する値はそのまま返す。4 版の実 stdio 試験がこれらの応答に日本語（ひらがな・カタカナ・漢字）がないことを確認する。

対象を特定できない旧デーモンの `-32001` は `NOT_FOUND` と読む。現行デーモンはバンドル・保存ジョブ・リース・ビューポートにそれぞれ `BUNDLE_NOT_FOUND`・`JOB_NOT_FOUND`・`LEASE_NOT_FOUND`・`VIEWPORT_NOT_FOUND` を付ける。対象端末なしは `DEVICE_NOT_FOUND`、端末用 JAR の欠落は `INSTALLATION_INCOMPLETE`、保存に必要なパラメータ・チャンク・ジャーナルの欠落は `SAVE_FAILED` とし、いずれも従来の数値コード `-32001` を維持する。このうち再試行可能なのは端末未接続だけで、IDE は接続を維持する。

`arb_inspect_frames` は映像のないバンドルと 0 フレームの映像をメタデータ・描画とも `NO_VIDEO`（`-32602`）で返す。`mode: "tap_crop"` の `tap_crop` は `include_images` に関わらず非 null で、描画と同じ純関数 `arb-media::tap_crop_rect`（K21）の矩形・`tap_rel` を返す。回転を含む映像では、各 GOP の H.264 ヘッダーから対象フレームの寸法を読み、画像を復号せずに概要と調査の座標を求める。画像外の `tap_x`／`tap_y` はメタデータでも描画と同じエラーになる。`tap_crop` の `tap_index` が概要タップの範囲外なら `INVALID_PARAMS`（`-32602`）とし、`details` に `field`、指定値 `got`、件数 `overview_tap_count`、上限 `allowed_max`（0 件は null）、診断文 `cause` を入れる。`hint` は件数に応じて有効範囲、または `tap_index` を外して映像ピクセル座標 `tap_x`・`tap_y` を指定する方法を案内する。

| 用途 | `tools/list` の公開名（21 件） |
| --- | --- |
| 状態・端末・設定 | `arb_status`、`arb_devices`、`arb_config_get`、`arb_config_update` |
| キャプチャ制御 | `arb_capture_start`、`arb_capture_stop` |
| 保存・調査開始 | `arb_save`、`arb_save_logs`、`arb_screenshot`、`arb_save_and_inspect`、`arb_jobs` |
| ライブラリ | `arb_list_bundles`、`arb_trash_bundle`、`arb_restore_bundle`、`arb_gc_bundles`、`arb_forget_bundle` |
| 保存物の調査 | `arb_timeline_overview`、`arb_query_logs`、`arb_inspect_frames` |
| 書き出し | `arb_export_trim`、`arb_export_frame_png`（4 版とも `output_path` か自動命名の `output_dir` のどちらか一方が必須。どちらも既存ファイルを上書きせず、`overwrite` 引数はない。明示パスの衝突は `-32002`） |

`2025-11-25` の `arb_export_trim` は `trash_original`、`arb_screenshot` は `overwrite` の指定自体を拒否する。以前の 3 版は互換用に `false` のみ受理する。両ツールの `destructiveHint` は全版で `false`。元バンドルの退避は `arb_trash_bundle` で明示する。保存秒数の正本は `duration_secs`、バンドル指定は `bundle_id`。`arb_export_trim` の既定形式 `share_mp4` は `export.share_mp4` に渡し、`keep_bundle=false` が既定。`format=bundle` は `export.trim`。呼び出し別名 `arb_export_share_mp4` と `arb_trim_bundle` は列挙数に含めない。CLI の `--in-time-ns`／`--out-time-ns` と MCP の `in_time_ns`／`out_time_ns` は同じ実時間の対で、フレーム指定との優先順位・端点・成果物は [SPEC-03](SPEC-03-protocol-media.md) に従う。[stdio 実装](../../core/crates/arb-cli/src/mcp.rs)

別名組（bundle_id／bundle_id_or_path、duration_secs／window_secs／duration_sec、note／memo）は表の `allowEqual` に従い、指定したキーがすべて同じ値なら 1 つの指定として正本名に統合する。1 つでも値が異なれば、指定した全キーを `details.conflicts` に入れて `INVALID_PARAMS`（-32602）とする（3 キー同時指定も全件比較）。整数は比較前に正規化するので 10 と 10.0 は同値。排他組（cursor／after_seq、level／min_level、start_ns／start_frame／start_offset_ms、end_ns／end_frame／end_offset_ms、output_path／output_dir）は同値でも併用を拒否する。非推奨の別名は `inputSchema` に載せないが実行時は受理し、検証より前に正本名へ統合する。別名の型・範囲の誤りは呼び出し側が使った名前で報告する。バンドル指定は正本名 `bundle_id` を `required` とする。保存 3 ツールは duration_secs、note、dest_dir、drain_timeout_ms を共通に受理する。調査・書き出し 5 ツールは bundle_id を使う。cursor と after_seq、スクリーンショットと PNG 書き出しの output_path と output_dir は各組で片方だけ指定する（PNG 書き出しはどちらか一方が必須で、両方は details.conflicts、どちらもなければ details.one_of_required）。検証失敗の details には衝突引数名、許容範囲と入力値、列挙候補、型または必須キーを入れ、message と hint で修正方法を示す。未知の引数に近い綴りの既知引数があれば `details.suggestions` と hint に候補を示す。

管理域（データディレクトリ配下の bundles）外への保存（dest_dir、output_dir_override）は unmanaged で arb_gc_bundles の物理削除対象外です。実体を手動で移動・削除し、元の保存先が missing になったら arb_forget_bundle で登録を解除します。

### 一覧のページ送り・退避／復元の軽量応答・表示パス（#586-E・F）

`arb_list_bundles` は `(created_at_utc, bundle_id)` の降順（新しい順、同時刻は ID の降順、作成時刻を読めない旧記録は末尾）で 1 ページを返す。`limit` は既定 **20**、範囲 1〜200（範囲外は `-32602`）。応答は `bundles` に加えて `total_count`（`state` で絞った全件数）・`has_more`・`next_cursor`（`has_more` が false なら null）を必ず返す。次ページは `next_cursor` を `cursor` にそのまま渡し、カーソルの直後（キーが厳密に小さい行）から返すので、途中で保存が増えても辿った行は欠落・重複しない。新しい保存は先頭ページに現れる。発行していないカーソルは `INVALID_PARAMS`（`details.field: cursor`）。ページ送りは MCP と CLI の投影で行い、デーモンの `bundle.list` は IDE が読む全件一覧のまま変えない。CLI の `bundles list` は `--limit`／`--cursor` を指定したときだけ同じ順序・カーソルで 1 ページを返し、省略時は従来どおり全件を返す。MCP の一覧行は 4 版とも `created_at_utc` だけを返し、重複する互換名 `created_utc` を載せない（デーモン RPC と IDE は従来どおり両方を読める）。

`arb_trash_bundle`／`arb_restore_bundle` は 4 版とも既定で `bundle_id`・`state`・`trashed_at_utc`・`disk_state` の 4 項目（契約試験のバンドルで 116 B）だけを返す。`verbose: true` で一覧と同じ全項目（同 454 B）を返す。デーモンの `bundle.trash`／`bundle.restore` の応答は IDE 互換のまま変えない。

MCP・CLI の一覧行と退避・復元行の `path` は表示用の形にする。`arb-os::display_path` が Windows の拡張長プレフィックスを外し、`\\?\C:\…` を `C:\…`、`\\?\UNC\server\share\…` を `\\server\share\…` にする。外した形が同じファイルを指すときだけ外し、`.`／`..`・末尾の `.` や空白・`/`・空の要素・予約デバイス名（`CON`、`NUL.txt`、`COM1` など）・不正文字を含むパス、259 文字（UTF-16）を超えるパス、ボリューム GUID などそのほかの形はそのまま返す。純粋な文字列関数なので全 OS で同じ規則を試験する。カタログ内部で比較に使う正準パスは変えない。

## 証跡を保存し調査する

1. `arb_capture_start` の明示 `serial` は接続・取得開始後にだけ `device_serial` と `capture_enabled=true` を保存する。期限までに選べなければ `isError: true` の `DEVICE_NOT_FOUND`（`details.serial`・`selection`（`status`、`other_online_serials`）・`config_changed: {}`・`wait_timed_out`）で設定を変えず、hint は `arb_devices` と他のオンライン端末、オフライン端末を予約する `arb_config_update` を案内する。録画中に同じ serial か省略で呼ぶと `started: true`・`already_active: true` の冪等な成功、別 serial は `CONFLICT`（`details.active_serial`・`requested_serial`、hint は「端末を切り替えるには `arb_capture_stop` の後に開始してください。」）。serial 省略で端末を待つ場合は開始意図を保持し、`warnings` に `waiting_for_device`（`WarningDetail`）を載せる（[端末選択表](device-selection-policy-table.json) CI-01〜09）。`wait_connected` は既定 false。true なら `wait_timeout_ms`（既定 5,000、最大 30,000 ms）まで未列挙・オフラインの対象を再探索し、今回の取得世代の接続成立を待つ。serial 省略の期限切れは started=false、connected=false、wait_timed_out=true。複数候補からの選択待ちは速やかに返る。タイムアウト後も開始意図は保持する。明示 serial で端末を選べた後に接続確認だけが期限を過ぎた場合は確定済みで、`config_changed` に反映する。`connected` と `wait_timed_out` で結果を読む。
2. `arb_save_and_inspect` は保存後に概要・画面遷移・クラッシュ・エラーを調べる。エラーは 4 版とも `arb_timeline_overview` と同じ `timeline.overview` の集約を `error_logs`（`logs`、`total_matched`、`unique_count`、`returned_count`、`has_more`）で返し、`package`／`tag`／`exclude_tags` と `max_errors`（概要の `max_error_logs` と同じ。1〜200、既定 20）を同じ意味・型・検証で受ける。同じバンドルと条件なら、代表行・件数・`noise_candidates`・`screens`・`crashes`・`process_events`・警告コードは概要と一致する。トリム開始時に移動中の注入スワイプは `carried_in: true` と元の受信時刻を保持し、再書き出しにも使用する。保存 3 ツールで `info_codes` に `created_dest_dir` があれば、新版の要約で作成を明示する。複合結果の要約の警告数はトップレベル `warnings` の件数で、保存固有の警告は `save.warnings` に保持し、存在する場合は要約に `save_warnings` も表示する。トップレベルの `bundle_id` は `save.bundle_id` と同じ。絞り込み先の `package_filter.applied_to` は複合結果では `error_logs`、概要では `error_log_highlights` を指す。`has_more` で、より多くのグループを返せるときだけ `continuation` に `arb_timeline_overview` の呼び出し（`bundle_id`、`max_error_logs`、渡した条件）を入れ、それ以外は null。上限 200 グループを返し終えた残りは `raw_query` のページ送りで読む。`raw_query` には生の E・F 行を先頭から読む `arb_query_logs` の呼び出し（`bundle_id`、`min_level: E`、`bucket: main`、渡した `package`／`tag`／`exclude_tags`）を常に入れる。`arb_query_logs` は概要と同じ規則で除外するので、`raw_query` の行はグループの元になった行と一致する。continuation は上限を広げて先頭から再取得する。`summary` は `timeline.summary` の応答をそのまま返す。保存に成功した後の照会失敗でも保存結果を保持する。`memo` を保存 RPC の `note` に渡して永続化し、複合結果にも添える。`failed_retryable` の場合はジョブ情報を保持する。CLI の `jobs` と MCP の `arb_jobs` から再試行・出力先変更・破棄ができる。
3. `arb_query_logs` と CLI の `logs` は既定で主タイムライン（`bucket=main`）を検索する。既定 `limit` は **100**、内部の `bundle.query_logs`／`timeline.query_logs` は既定で `bucket=all`、`limit` は **10,000**。CLI とデーモン RPC は 1〜100,000、MCP の `arb_query_logs` だけ 1〜**500** で、範囲外は `details`（`field: limit`、`min`、`max`、`got`）と cursor でのページ送りを案内する hint を返す。MCP の本文が 48 KB（49,152 バイト）を超える場合は先頭行を必ず残して後続行を次ページに回し、`has_more: true`、最後に返した行の `seq` を `next_cursor`、`truncated_by_byte_budget: true` を返す（通常は false）。1 行だけで 48 KB を超えてもその 1 行を返して進むため、cursor で辿ると一致行は欠落・重複なく 1 回ずつ返る。`total_matched` は条件全体、`returned_count` はこのページ。通常ページは `has_more` と `next_cursor` を返す。次回の `cursor` にそのまま渡す。古い `after_seq` と同時指定してはならない。末尾抽出で古い一致を落とした場合は `has_more` が真でも前方カーソルはない。`fields` は `compact`（`seq`、`timestamp_utc`、`offset_ms`、`frame_index`、`level`、`tag`、`message`、`package_name`）か `full`（デーモンの全項目）。既定は全 4 版で `compact`。`full` は全版で明示指定できる。compact は全行の `boot_id` が同じなら最上位の `boot_id` に 1 回だけ出し、混在時は最上位を null にして各行に残す。行・順序・件数・カーソルは `fields` で変わらない。100 行の実測は本文 25.8 KB（full は 64.5 KB）。2025-06-18 以降の応答全体は本文に 1 行要約を足した 26.0 KB（full は 64.7 KB）で、本文の二重送信はない。
4. `whole_word` は keyword／tag の両端を単語境界（英数字・アンダースコア以外、または文字列端）に制限する。`level` は大文字小文字を区別せず V/D/I/W/E/F、VERBOSE/DEBUG/INFO/WARN/WARNING/ERROR/FATAL/ASSERT。完全一致で検索する。排他の `min_level`（CLI は `--min-level`）は V/D/I/W/E/F の大文字 1 字を受理し、指定以上の行を選ぶ。CLI と MCP は同じ接続の `system.hello.log_min_level` が true のときに限り下限付き検索を送る。未対応なら -32601 と arbd の更新案内を返す。`exclude_tags`（CLI は `--exclude-tag` を繰り返す）は `timeline.overview` と同じく、指定したタグと完全一致（大小無視）する行を除く。省略時と空配列は除外しない。1 件以上の除外は `system.hello.log_exclude_tags` が true の接続だけに送り、未対応なら同じく -32601 を返す。空配列は旧 arbd にもそのまま送る。`start_ns`／`end_ns` は端末 boottime の ns で、バンドルの `epochs` と同じ軸（バンドル先頭からの相対値ではない）。`start_offset_ms`／`end_offset_ms` は行の `offset_ms` そのもの（バンドル先頭基準の ms、両端を含む）で、0 方向へ切り捨てた `offset_ms` が範囲内の行をちょうど選ぶ。複数 boot でも各行の boot の原点を使い、位置不明の行は含めない。開始が終了より後の指定は `-32602`。CLI と MCP は同じ接続の `system.hello.log_offset_range` が true のときだけこの範囲を送り、未対応なら -32601 を返す。ns・フレーム・ms の 3 方式は排他（`details.conflicts`）。未定義値は拒否。旧 2 版の MCP だけは A を F として受理する。
5. 各行の `timestamp_utc` はログヘッダ由来のミリ秒 UTC、`offset_ms` は同じ boot の映像先頭（なければ epoch 開始）からの差、`frame_index` はその時刻の表示フレーム。同期できない行の相対時刻・フレームは null。映像がない場合もフレームを捏造してはならない。画面区間は `start_ns`／`end_ns` に加えて、ログ行と同じその boot の原点（先頭フレームの表示開始、映像がなければ epoch 開始）からの `start_offset_ms`／`end_offset_ms` を返す。複数 boot のバンドルで区間の boot を先頭フレームから決められなければ null。フレーム調査の各フレームは、`arb_export_trim` の `in_time_ns`／`out_time_ns` にそのまま渡せるメディア時刻 `offset_ns` と `offset_ms` を返す（`timestamp_ms` は互換の同値）。概要の `taps[]` はログ行と同じ原点（そのタップの boot の先頭フレーム表示開始、なければ epoch 開始）からの `offset_ms`、スワイプの終点は `end_offset_ms` を返す。複数 boot でも同じ時刻のログ行と一致する。旧名 `t_ms`／`end_t_ms`（先頭 boot の原点）は互換のため残すが非推奨。`time_zone` は既定 `utc` で、応答はホストのタイムゾーンに依存しない。`host` のときだけ、数値オフセット付き RFC 3339 のローカル時刻（オフセットは分単位。秒単位の歴史的オフセットは 0 方向に切り捨て、同じ瞬間を表す）を返す。ログ行と代表行（`arb_query_logs`、`arb_timeline_overview`、`arb_save_and_inspect`）では `timestamp_utc` を `timestamp_local` に置き換え、行ごとに UTC を重複させない。数値オフセットで UTC へ戻せ、夏時間も行ごとに保つ。元の時刻が不明なら `timestamp_local: null`、ホストのオフセットを取得できない場合は同じ瞬間を `+00:00` で返す。一覧の `created_local` とスクリーンショットの `captured_at_local` は UTC に添える（`arb_list_bundles`、`arb_screenshot`）。`arb_screenshot` は `time_zone` に関わらずミリ秒 UTC の `captured_at_utc` を常に返す。`timestamp_local` は端末時計の整形で、ホスト側のログと照合するときは概要・状態の `device_clock_offset.offset_ms`（[SPEC-02](SPEC-02-time-selection-bundle.md)）を引く。応答の時刻は補正しない。公開引数の秒・ms・ns はそれぞれのフィールド名に従い、フレーム番号は 0 始まりである。
6. `arb_timeline_overview` のエラーは `package`／`tag`／`exclude_tags` を適用した E/F 主ログを優先度・タグ・本文で集約する。最新出現を代表とし、グループを最新側から上限まで選ぶ。`repeat_count`、`first_offset_ms`、`last_offset_ms` を返す。`total_error_logs` は生行、`unique_error_logs` はグループの総数、`error_logs_truncated` は省略グループの有無。全版の保存後調査もこの集約を使い、生行が必要なら `arb_query_logs` で読む。`noise_candidates` は除外の候補を示すだけで何も隠さない。条件適用後・表示上限前の E 行が 5 件以上で、10 件以上または本文の種類数の 2 倍以上あるタグを、件数の降順・タグの昇順で最大 5 件返す（`tag`、`total_count`、`unique_messages`、最頻の `sample_message`）。主ログに F 行があるタグとクラッシュ元の行のタグは含めず、`exclude_tags` で除いたタグも出さない。代表行・件数・クラッシュ・ログ検索の結果は推薦の有無で変わらない。除外は呼び出し側が `exclude_tags` で明示し、端末ごとの暗黙の既定除外は持たない（#574）。
   - タップ座標は座標系を名前で示す（#591）。`taps[]` と `arb_inspect_frames` のフレームの `tap` はどちらも、端末ディスプレイのピクセル `x_display`／`y_display`（校正済み・整数。表示寸法が不明なら null）と映像のピクセル `x_video`／`y_video`（K6 の写像。映像寸法が不明なら null で捏造しない）を返し、同じタップの `x_video`／`y_video` は両ツールで一致する。スワイプの終点は `end_x_display`／`end_y_display`・`end_x_video`／`end_y_video`。注入要求の `injected_inputs[]` は `x_display`／`x_video` に加えてスワイプ・ドラッグの終点 `end_x_video`／`end_y_video` を返す。注入の `end_offset_ms` は受信時刻＋明示された要求時間で、実行完了時刻ではない。要求時間または原点が不明なら null。旧名の `x`／`y` は各ツールの従来の意味（概要は保存座標、フレーム調査は映像ピクセル）のまま残すが非推奨。保存済みの座標は書き換えない。
   - `device_clock_offset` に、このバンドルの端末時計とホスト時計のずれを [SPEC-02](SPEC-02-time-selection-bundle.md) の規則で返す。`arb_status` の `status.device_clock_offset` はライブの値。
   - `package` が絞るのは `error_log_highlights` と `noise_candidates` だけ（#584）。`crashes`・`process_events`・`screens`・`app_logs` は全行を同じ順序で返し、各行に `matches_package`（`package_name` の完全一致）を付ける。`taps` には、その時刻に前面だった画面区間のパッケージ `foreground_package`（区間がなければ null）を付ける。未指定なら注釈も `package_filter` も付けない（`package_filter: null`）。前後の空白は除いて扱い、空文字列や空白だけの `package` は未指定と同じ。指定時の `package_filter` は `package`、`applied_to`、`annotated`、`matched_logs`（PID の帰属とログの信号で一致した全レベルの主ログ行）、`matched_error_logs`（`total_error_logs`）、`matched_crashes`、`matched_process_events`、`matched_screens`、`known_packages_sample`（画面・クラッシュ・プロセス終了・アプリログ、次にログ行のパッケージから最大 10 件、昇順）。ログ・クラッシュ・プロセス終了・画面・アプリログのどれにも一致しなければ、`warnings`（`WarningDetail`）に `package_not_seen`（`details` は `package` と `known_packages_sample`）を必ず 1 件返す。
   - `crashes[]` の各要素は保存済みの項目に加え、読取時に導く `stack_top`（同じ PID・boot の `AndroidRuntime` の `FATAL EXCEPTION` ブロックの先頭 `at` 行最大 10 行と、それより深い最初のアプリ行。最大 11 行）・`first_app_frame`（`package_name` に一致する最初の `at` 行）・`caused_by`（最後の `Caused by:` 行）を返す。ブロックは元の行から前後 64 行・±2 秒で探し、なければ null（`am_crash` だけのクラッシュも同じ）。保存物は書き換えないので既存バンドルにも効く。`error_log_highlights` の `AndroidRuntime` 行がクラッシュのブロックに属するときは `crash_index` でその要素を指し、切り詰めた本文から全スタックへ辿れる。
   - `process_events[]` はクラッシュ以外のプロセス終了（`force_stop`・`lmk_kill`・`anr`・`died`・`killed`）を `kind`、`package_name`、`pid`、`reason`、`boottime_ns`、`offset_ms`、`frame_index_hint`（ログ行と同じ座標）、`source_log_seq`、`is_crash: false` で返す。採用する記録と統合規則は [SPEC-07](SPEC-07-device-capture-audio-input.md) と [共有表](crash-detail-table.json) に従う。
7. 新規記録は一覧の `created_at_utc` もミリ秒 UTC。`verbose: true` の退避・復元の応答行も一覧と同じ集計を持つ。最新 MCP では保存結果・概要に同型の `logcat_completeness` を返す。保存結果の警告は `warning_details`（共通型 `WarningDetail`。必須の `code`・`message` と任意のオブジェクト `details`）が正本で、`warning_codes`・`warnings` は同じ順序・同じ長さの射影。旧デーモンの応答で `warning_details` がなければ MCP が同じ位置の組から補う。`log_coverage_ms`・`video_coverage_ms`・`carried_in_frame`・`static_hold_ms`・`info_codes` は [SPEC-02](SPEC-02-time-selection-bundle.md) の被覆と引き継ぎをそのまま返す。概要 RPC は状態名に加え `logcat_completeness_detail` を返す。状態・停止ツールの `audio_reason` は先頭の要約を最大 256 文字にする。`drain_timeout_ms` の有効範囲は 0〜5000 ms。

[検索・出力](../../core/crates/arbd/src/inspect_export.rs)・[CLI の入口](../../core/crates/arb-cli/src/main.rs)・[保存尺の定義](SPEC-02-time-selection-bundle.md)

開始・停止は変更した設定を `config_changed` の各キーに [変更前, 変更後] で返す。変更なしは空オブジェクト。開始の `serial_source` は引数・設定・自動選択をそれぞれ `argument`・`config`・`auto` とする。状態と録画対象の意味は [SPEC-07](SPEC-07-device-capture-audio-input.md) に従う。旧デーモンではこれらの追加項目を省略できる。

### Resources・Prompts・Tasks

| 機能 | 必須の挙動 |
| --- | --- |
| Resources 2 件 | `arb://status` と `arb://bundles` は JSON |
| Templates 6 件 | `arb://bundles/{bundle_id}/` 以下の `manifest`、`screens`、`crashes`、`logs{?min_level,package,cursor,limit}`、`frame/{frame_index}`（PNG）と、`arb://schemas/{tool}`（交渉版の `outputSchema`） |
| ログのリソース（#586-D） | `arb://bundles/{bundle_id}/logs` は同じ変数の `arb_query_logs`（主タイムライン、`fields: compact`、既定 100 件、本文 48 KB まで）と同じ行・順序・件数を返す。RFC 6570 のクエリ変数 `min_level`（V/D/I/W/E/F）、`package`（空白以外）、`cursor`（前回の `next_cursor`）、`limit`（1〜500）を各 1 回まで受け付け、未知の変数・重複・範囲外は `-32602`（`details.field`）。続きがあれば `next_uri` に `cursor` を付けた次の URI を返し、なければ null（`next_uri` は 48 KB の予算に数えないので、行の分割は境界付近でも `arb_query_logs` と一致する）。`logs` 以外のリソースにクエリを付けても `-32602` |
| スクリーンショット | `arb_screenshot` は全 4 版で `include_image=false` が既定（保存パスとメタデータ）。全版の本文に `path`・`file_uri`・`resource_links` を返し、2025-06-18 以降は同じ参照を resource_link ブロックにも載せる。画像は `resources/read` で遅延取得する。全版で true なら PNG を同梱。保存先の衝突時は全版で別の output_path を案内する |
| 画像 | `arb_inspect_frames` の `include_images` は既定 false。メタデータと `resource_link` を返し、必要な画像だけ `resources/read` で取得。本文は true／false で同じ形（`screens` に画面を 1 回ずつ並べ、各フレームは `screen_index` で参照）。true は描画した画像を content の image ブロックに足し、キャッシュの `png_path`・`png_bytes_len` とクロップ情報を返す。画像は 4 版とも既定 `image_format: "jpeg"` で、描画した PNG を縦横比を保って長辺 1,024 px 以下に縮め、品質 80 の JPEG（`mimeType: image/jpeg`）にする（寸法計算は K23）。劣化のない画像が要るときは `image_format: "png"` で従来の PNG（`image/png`）を返す。本文の `image_format`・`image_bytes_len`・`image_width`・`image_height` は添付した画像の形式・バイト数・寸法で、`include_images: false` では null。JPEG に未対応の旧 arbd では PNG を返し、`warnings` に `jpeg_unavailable` を載せる。キャッシュの PNG・フレームのリソース・`arb_export_frame_png`・`arb_screenshot` は PNG のまま変わらない。取得していない項目は null。スクリーンショットは保存した PNG の file URI を全版の resource_links に載せる。同一セッションの直近 256 件は resources/read で取得でき、保存時と SHA-256 が異なる場合は RESOURCE_NOT_FOUND を返す。対象端末がオフラインのときは DEVICE_NOT_FOUND で再接続を案内する。保存系 3 ツールとフレーム調査は全版の本文先頭で `resource_links`（uri、name、mimeType の配列）を返す。2025-06-18 以降は同じ参照を resource_link ブロックにも載せる |
| Prompts | `investigate_crash`、`triage_recent_bug`、`safe_cleanup_review`。`completion/complete` は参照・引数を検証し、バンドル ID の前方一致を最大 100 件返す |
| 進捗・ログ | 進捗トークンがあれば `notifications/progress` はそのトークンと増加する値を返す。`logging/setLevel` は RFC 5424 の debug／info／notice／warning／error／critical／alert／emergency を受け付ける。しきい値以上を `notifications/message` で送る。失敗は error、トークンのない詳細な段階通知は debug |
| Tasks | 2025-11-25 の任意機能。開始・保存・保存して調査・トリム／共有出力が対応。`tasks/get`、`tasks/list`、`tasks/result`、`tasks/cancel`。セッションあたり上限 64、保持期限は作成時から既定 60 秒、指定時 1〜3,600,000 ms。実行中は期限だけで消さない |
| 待機・キャンセル | 結果待ちとキャンセルを同じ stdio で処理できる。キャンセル後の新たな処理を止める。既にデーモンが受理した変更は完了し得る。Task 非対応ツールへの `task` 指定は `-32602`。`tasks/get`・`tasks/result`・`tasks/cancel` の `taskId` は欠落／文字列以外／未知または失効を別々の理由付き `-32602` で返す。終了済みタスクの再キャンセルも `-32602` |

[リソースとプロンプト](../../core/crates/arb-cli/src/mcp/resources.rs)・[タスク管理](../../core/crates/arb-cli/src/mcp/tasks.rs)・[MCP Tasks 原仕様](https://modelcontextprotocol.io/specification/2025-11-25/basic/utilities/tasks)

## CLI との一致・仕様 vs バグ

| 操作 | 正常仕様 | バグ |
| --- | --- | --- |
| 同じ条件で MCP と CLI のログを検索 | 同じ 100 件の既定と継続条件。CLI は `--limit`／`--cursor`／`--whole-word` を提供 | 同一 seq をページ境界で落とす、不正な level を無条件扱いする |
| PNG の自動命名 | `arb_export_frame_png(output_dir)` と `png --out-dir` は同じ保存先選択で一意名を付ける | 既存ファイルを置き換える、両方の指定を黙って片方に寄せる |
| GC プレビュー | `arb_gc_bundles(dry_run: true)` と `bundles gc --dry-run` は能力確認後に候補と保護理由を返す | 旧デーモンが未知引数を無視して削除し得る状態で要求を送る |
| 保存の再試行待ち | CLI は終了値 3、MCP は `isError: true` とジョブ情報 | JSON-RPC の通信成功だけで保存完了とする |
| 端末が見つからず待機期限切れ | 開始意図と未接続を別々に通知 | 開始成功だけを根拠にフレーム取得済みとする |
| 既定の `include_images: false` で `tap_crop` を調べる | 描画と同じ矩形の `tap_crop` を返す | `tap_crop` が null で、映像ピクセルと端末ピクセルの区別もつかない（#591） |
| `time_zone: host` でログを検索 | 各行は数値オフセット付き `timestamp_local` だけ | 行ごとに UTC とローカルを重複させる |
| 存在しない `package` で概要・保存して調査 | `error_log_highlights` は 0 件、他の配列は全件に `matches_package: false`、`warnings` に `package_not_seen` と `known_packages_sample` | 画面・クラッシュ・タップを無注釈・無警告で返し、絞り込み済みと誤認させる（#584） |
| 未接続・typo の serial で開始 | `DEVICE_NOT_FOUND`、設定・録画は不変、直後の引数なし開始は従来の端末で録画 | 接続前に `device_serial` を上書きし、存在しない端末を待ち続ける（#583） |
| 録画中に別 serial で開始 | `CONFLICT`、既存の録画と設定は不変 | 既存の取得を止める、黙って切り替える |
| Tasks のキャンセル | 以後の段階を停止、発行済み成果物は残り得る | 自動ロールバック済みと断定する |

根拠は Trail #101・#133／PR #538、#151／PR #554、#153／PR #556、TCB-19／21。[実 stdio 契約試験](../../core/crates/arb-cli/tests/stdio_contract)・[エラー・保存結果表](ui-feedback-contract-table.json)

保存先の事前検査でディレクトリを新規作成した場合、保存結果（出力先変更・再試行可能な保存失敗を含む）の info_codes に created_dest_dir を含める。全保存ジョブを arb_jobs の list で確認し、retry、retarget（保存先省略で管理域）、discard で操作できる。RPC の save.list_jobs、CLI の jobs list --state、MCP の list に共通する state は all（既定）、failed_retryable、completed、discarded、in_progress（pinned・draining・materializing）を受ける。MCP は pin 件数を返し、daemon RPC は IDE 用の ID 配列も返す。arb_status の save.failed_jobs と save.oldest_failed_job_id で滞留を確認できる。

## 入力の観測範囲

状態・概要・保存して調査は input_capture を返す。physical.input_events は生入力行、gestures は認識済み操作数。生行数を保存していない既存バンドルは null。tap_records はライブの生行数の互換名。概要の taps は物理入力で、注入要求は injected_inputs に格納する。injected.commands は未知の要求も含み、gestures は tap・swipe・draganddrop の要求数。抽出件数は全件を数え、概要の注入明細は JSON 換算 256 KiB までを収録する。injected_inputs_truncated が true の場合、後続の元ログは arb_query_logs でタグ adbd を指定して確認できる。

## 調査・書き出しの明示指定と警告

`single` は `frame_index` または `frame_indices`、座標を直接渡す `tap_crop` は `frame_index` が必須。ログ検索の開始・終了はそれぞれ ns・フレーム・バンドル先頭基準の ms のうち 1 つを選ぶ。MCP のフレーム範囲と時刻範囲は排他で、片端ずつの混在でも送信された全フィールドを `details.conflicts` に返す。3 つの出力ツールの `output_path` は絶対パスで、ディレクトリ指定（トリムは `dest_dir`、PNG は `output_dir`）と併用できない。トリムの範囲を省略するには `full_range: true` を指定する（フレーム・時刻範囲との併用は `details.conflicts`）。既定の保存先は `output_path`、file URI の `resource_links`、`info_codes` の `default_export_dir` で確認できる。バンドル形式や `keep_bundle=true` でも MCP で指定できる出力先は 1 つ。`output_path` は共有 MP4 のコピー先を指定して本体の保存先は既定に任せる。`dest_dir` は自動命名で保存先を選ぶ。そのため本体の既定保存先を使った場合は、コピー先を指定しても同じ情報を返す。単一フレームと直接座標のクロップで両方の番号を指定する場合、一覧は同じ番号の 1 要素に限る。複数フレームは contact_sheet で指定する。共有 MP4 の明示パスの拡張子は .mp4（大小無視）。スクリーンショットとフレーム PNG の明示パスは拡張子 `.png` が必須（大小無視）。引数違反は `INVALID_PARAMS`。間引き・焼き込み 0 件などの追加情報は `warnings` の各 `WarningDetail` に格納する。


## 調査・保存・整理の入口

直近の不具合は `arb_status` で録画と入力を確認し、`arb_save_and_inspect` のクラッシュ・プロセス終了・画面・物理入力・注入要求から対象を選ぶ。保存済みなら `arb_timeline_overview` から開始する。対応するフレームを single で開き、前後の範囲を指定してログを確認する。ログだけ保存する `arb_save(logs_only: true)` と互換名 `arb_save_logs` は同じ保存 RPC を呼ぶ。

`arb_status` は録画・バッファ・入力・保存ジョブ・自動保存を要約する。attention には非ゼロの復旧件数、設定の警告、失敗ジョブだけを載せる。4 版とも `verbose: true` で従来の hello・status・input_capture を取得できる。端末時計の差は要約の `device_clock_offset` と詳細の `status.device_clock_offset` に返す。未接続時は `offset_ms: null` と理由を返す。待機期限がないときは null とする。

`arb_gc_bundles({})` と `bundles gc` は能力を確認した上で候補と回収見込みを返す。対象を確認してから MCP は `dry_run: false`、CLI は `--yes` で実行する。デーモンの `bundle.gc` は省略時に本実行し、IDE の既存操作と互換である。
