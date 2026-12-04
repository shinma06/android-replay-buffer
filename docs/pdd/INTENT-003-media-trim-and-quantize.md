# INTENT-003: 実時間トリム・tick 量子化・オーバーレイ境界

- 対象 / Target: `core/crates/arb-verified/src/timeline.rs`
- 本番の呼び出し元: `core/crates/arb-media/src/timeline.rs`（再輸出と `f64` の描画座標）、`mp4.rs`（オリジナル保存の PTS）、`trim.rs`、`burn_in.rs`、`playback.rs`、`core/crates/arbd/src/trim_range.rs`・`media_engine.rs`・`inspect_export.rs`
- 関連する要求 / Related requirements: [SPEC-02「時間と選別」](../specs/SPEC-02-time-selection-bundle.md)、[SPEC-03「メディア」](../specs/SPEC-03-protocol-media.md)、[状態の所有者と影響範囲](../specs/README.md)
- ミュータント: [`mutants/timeline.json`](mutants/timeline.json)（109 体）

## 1. 目的 / Purpose

Studio で選んだ半開区間 `[IN, OUT)` を、CLI・MCP と同じ映像サンプル列に変換します。静止画の途中を切っても先頭の絵を保ち、最後の絵を OUT まで表示します。

この変換の整数規則（時刻の正規化、フレーム検索、区間の交差、tick への丸め、焼き込みトラックの境界）を 1 つの純粋な関数群に集め、任意の長さと `i64`／`u64` 全域で証明します。`arb-media` はこの関数を直接呼び、整数の判定の写しを持ちません。

これがないと、1 ns・1 tick の取り違えが 3 枚までの有界検査をすり抜けます。たとえば、長い静止画の最後の hold が `u32` で切れる、サブフレームの切り出しで 0 tick のサンプルが出る、OUT ちょうどの絵が 1 枚ずれる、といった不具合です。Kani の K10・K13・K25 は引き続き同じ入口を小さな入力で照合します。

## 2. 不変条件 / Invariants

各行の定理は、実行関数の `ensures` だけを前提に、仕様関数を使わない形で言い直しています（`lemma_*_result`）。仕様関数の定義を緩めても、この言い直しが落ちます。

### K10: 時刻の正規化とフレーム検索

| ID | 不変条件（自然文） | Verus での表現 | 範囲 |
| --- | --- | --- | --- |
| N1 | 空列は空列。先頭は 0。以降は「先頭との差（飽和）」を、「直前の値 + 1」以上、「`i64::MAX` − 残りの境界数」以下に収めた値。結果は狭義単調増加で、全サンプルと排他的終端に 1 ns ずつ残る。元が狭義増加で幅が `i64::MAX` 未満なら、差をそのまま保つ | `normalized_timestamps`、`normalized_entry`、`lemma_normalized_result`、`lemma_normalization_exact` | 任意長の `i64` 列 |
| N2 | viewport の wire は 100,000 枚以下のときだけ時刻表を載せる | `viewport_table_fits`、`lemma_viewport_result` | 全 `usize` |
| N3 | 空列の終端は 0。それ以外は「最後の開始 + 尺」を `i64::MAX` で飽和させた値。尺は正の明示値、直前との差、fallback の順に選び、1 ns 以上にする | `end_ns`、`tail_duration`、`lemma_end_result` | 任意長、全 `i64` |
| N4 | 整列済みの表で、表示フレームは「開始 ≤ t」の最後、inclusive OUT は「開始 < t」の最後。該当がなければ先頭、空の表は `None`。時刻を進めても表示フレームは戻らない | `frame_at_time_ns`、`out_frame`、`selected`、`lemma_frame_lookup_result`、`lemma_display_monotone` | 任意長、全 `i64` |
| N5 | フレームの右境界は次の開始、最後のフレームでは終端。狭義増加で終端より前に終わる表では、右境界を OUT にすると同じフレームに戻る | `out_time`、`lemma_out_round_trip_result` | 任意長 |

### K13: トリムと量子化

| ID | 不変条件（自然文） | Verus での表現 | 範囲 |
| --- | --- | --- | --- |
| T1 | 表が空でなく、先頭が 0、狭義単調増加、末尾 < track end、かつ `IN < OUT ≤ track end` のとき、そのときに限り成功する | `trim_intervals` の `r is Ok <==> …`、`lemma_trim_result` | 任意長の `u64` 列 |
| T2 | 結果は交差する連続フレーム `first..=last`。各尺は表示区間と `[IN, OUT)` の交差長で正。累積尺は各切断点 − IN、合計は厳密に OUT − IN | 同上 | 同上 |
| T3 | どの相対時刻 `t` でも、出力に映るフレームは元映像の `IN + t` に映るフレーム（開始 ≤ `IN + t` の最後）と同じ | `same_picture`、`shows_floor_frame`、`lemma_trim_result` | `0 ≤ t < OUT − IN` の全て |
| Q1 | 尺と timescale が正、総 ns が `u64` に収まり、`枚数 ≤ T ≤ u64::MAX`、各差分が `u32` に収まるとき、そのときに限り成功する | `quantize_durations_ns_to_ticks` の `r is Ok <==> ticks_fit(..)`、`lemma_quantize_result` | 任意長、全 `u32` の timescale |
| Q2 | `R(s) = floor((s × timescale + 500,000,000) / 1,000,000,000)`、`T = max(1, R(総 ns))`。各累積境界は `R(累積 ns)` を「直前 + 1」以上、「T − 残り枚数」以下に収めた値。各 tick は 1 以上で、合計は厳密に T | `tick_boundary`、`tick_target`、`quantized` | 同上 |
| Q3 | 総尺の誤差は半 tick 以内。丸めが 0 で 1 tick に引き上げた場合は 1 tick 未満。全サンプルが 1 tick 以上の長さなら、どの累積境界も半 tick 以内に収まり、借りも予約も起きない | `lemma_rounded_half_tick`、`lemma_quantize_drift_free`、`lemma_quantize_result` | 同上 |
| Q4 | トリム後のトラックは、2 枚以上で `R(総 ns) < 枚数` のときだけ timescale を引き上げる。新しい値は `総 ns × scale ≥ 枚数 × 1,000,000,000` を満たす最小の値で、1 GHz 以下。それ以外は元の timescale を保つ | `quantize_trim_durations`、`trim_scale`、`lemma_raised_scale_suffices`、`lemma_trim_scale_bounded`、`lemma_trim_quantize_result` | 同上 |

### オリジナル保存の PTS

`arb-media/src/mp4.rs` は PTS 列を `quantize_save_pts` に渡す。各正の間隔が最低 1 tick を持つまで timescale を倍増し、重複・逆行の箇所で連続列の起点を更新する。既定尺と明示した末尾 hold は元時計の tick を同じ倍率で換算する。各差は 1〜2,147,483,647 tick に収め、収まらない場合は書き出しを拒否する。`lemma_save_prefix` は任意長の連続列で、どの境界まで足してもその時点の誤差が半 tick 以下であることを示す。変異は個別丸め・短い間隔の無視・末尾の取り違えと、公開契約・仕様の弱化を検査する。

### K25: オーバーレイ境界

| ID | 不変条件（自然文） | Verus での表現 | 範囲 |
| --- | --- | --- | --- |
| O1 | 境界列は入力から 1 通りに決まる。最初は 0。以降は「現位置より後の最初の開始、なければ OUT」を目標にし、前進幅は `min(目標 − 現位置, 2,147,483,647)`。目標がなくなれば終わる | `boundary_at`、`boundary_after`、`hold_step`、`overlay_schedule` の `is_schedule` | 任意長の `u64` 列、全 `u64` の OUT |
| O2 | 昇順で OUT 以下の開始に対して、列は 0 で始まり OUT で終わる。各差分は `1..=i32::MAX`。全ての開始が境界に含まれ、どのサンプルも開始をまたがない。差分の総和は OUT | `lemma_overlay_result`、`lemma_boundaries_reach_out`、`lemma_boundaries_visit_start`、`lemma_step_sum` | 同上 |
| O3 | 境界が上限 `limit` 個を超えるとき、そのときに限り `None`。途中で黙って打ち切らない | `overlay_schedule` の `r is None <==> boundary_at(.., limit) is Some` | 全 `usize` の上限 |
| O4 | 焼き込み元の絵は、整列済みの表で「開始 ≤ 時刻」の最後。該当がなければ先頭、空の表は `None` | `picture_at`、`lemma_picture_result` | 任意長 |

公開実行関数は全域です。`lemma_kernel_accepts_all_inputs` は、表とスカラーを受け取る 13 個の入口の呼び出し前提が全入力で成立することを検査します。`example_*` は下の表の具体値で各契約が満たせること、定義が意図した値になることを示します。

## 3. エッジケースの判断 / Edge-case decisions

| 入力・状態 | 判断 | 理由 |
| --- | --- | --- |
| 同じ PTS、逆行する PTS、`i64` の端 | 正規化で 1 ns ずつ進め、終端の 1 ns も残す | 全サンプルに正の表示区間を与える |
| 未整列の表での検索 | 前提なしで呼べる。保証するのは範囲内の添字だけ | 旧形式の表でも標準の `partition_point` と同じ探索順を保つ |
| `OUT = 0` のオーバーレイ | 境界は `[0]` だけ | サンプル 0 個のトラック |
| 同時刻の画像とジェスチャー、OUT と同じ開始 | 境界は 1 回 | 尺 0 のサンプルを作らない |
| `u32::MAX` より長い最終 hold | `i32::MAX` ns ごとに分ける。4,294,967,301 ns は 2,147,483,647・4,294,967,294・4,294,967,301 に境界を置く | 差分を符号付きで読むプレーヤーに収め、切り捨てない |
| 昇順でない、または OUT を超える開始 | O1 の流れのとおりに進み、必ず止まる。O2 は保証しない | 焼き込み側が `BTreeSet` と `< end` の検査で前提を満たす（TCB-28） |
| `[1, 2998, 1] ns` を 1 MHz で量子化 | `[1, 1, 1]` tick | 途中のサンプルにも最低 1 tick を残す |
| 1 GHz の単一サンプル | `u32::MAX` ns は表現でき、1 ns 長いと `sample duration exceeds stts limit` | `stts` の差分は `u32` |
| `[1, 1] ns` を timescale 1 でトリム | timescale を 1 GHz に上げて `[1, 1]` tick | 元の時計では 2 枚に 1 tick ずつ配れない |
| 引き上げた timescale の `u32` 超過 | 起きない。`timescale overflow` は縮小変換の防御として残す | 各サンプルは 1 ns 以上なので、引き上げた値は 1 GHz 以下（Q4） |

## 4. 信頼境界 / Trusted boundary

このカーネルが証明に含めない部分は次のとおりです。

- **浮動小数点の描画座標**。`time_to_fraction`・`fraction_to_time` は `arb-media` に残し、Kani の `k10_fraction` と G3 が照合します。
- **呼び出し側の受け渡し**。焼き込みが開始時刻を昇順・OUT 未満で渡すこと、境界の隣接差を `u32` に変換すること、トリムが正規化済みの表と終端を渡すこと。前提は [TCB-28](../proofs/tcb-axioms.md) に記録しています。
- **前提つきの部品**。`display_cut` は射影が同じ添字に同じ値を返すこと、`preceding_frame` は切れ目が長さ以下であることを `requires` に持ちます。再生の `frame_at_time_by` が B-frame を除いた表示順でこの 2 つを使います。
- **メモリ確保**。Verus の計算モデルは `Vec` の確保が成功した場合を扱います。
- **OpenH264・VideoToolbox の復号／符号化、MP4 のバイト直列化、端末とプレーヤーの挙動**。G3、メディア統合試験、実機の受け入れで確認します。

## 5. ミューテーション非空虚一覧 / Mutation non-vacuity

従来の 99 体と保存 mux の 10 体が検証エラーで落ちます（`pdd-check.py --verify --mutations`）。各ミュータントは `witness` に、落ちるべき関数を 1 つ記録しています。

| 群 | 体数 | 壊す箇所 | 落ちる場所 |
| --- | --- | --- | --- |
| 本体 | 40 | 実行コードの一か所（境界の等号、丸め、予約、上限、探索の向き、timescale の引き上げ） | その実行関数の `ensures` |
| `spec-*` | 28 | 仕様関数の定義（hold の上限、境界列の前提と流れ、正規化の式、検索の等号、トラックの妥当性、交差長、丸めと境界式、成功条件、誤差上限） | `lemma_*_result`、`example_*`、流れの定理 |
| `contract-*` | 19 | 実行関数の `ensures`（必要十分の片側、各値の式、列全体の一致） | `lemma_*_result` |
| `domain-*` | 12 | 公開入口に余計な `requires`（小さな入力、整列済み、空でない） | `lemma_kernel_accepts_all_inputs` |

次の 3 つは他の句から導けるので、単独で弱めても呼び出し側の定理は変わりません。ミュータントには含めていません。

- トリムの「各尺は正」は交差長の式と範囲の句から、量子化の「各 tick は 1 以上」は累積境界の式から導けます。式ごと外すミュータント（`contract-trim-drop-exact-length`、`contract-quantize-drop-boundaries`）は落ちます。
- 量子化結果の定義 `quantized` の「1 以上」も同じ理由です。
