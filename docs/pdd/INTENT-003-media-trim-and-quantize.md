# INTENT-003　実時間トリム・tick 量子化・オーバーレイ境界

Studio で選んだ半開区間 `[IN, OUT)` を、CLI・MCP と同じ映像サンプル列へ変換する。静止画の途中を切っても先頭の絵を保ち、最後の絵を OUT まで表示する。[時間と選別の仕様](../specs/SPEC-02-time-selection-bundle.md)・[状態の所有者と影響範囲](../specs/README.md)

## 保証する性質

| 対象 | 入力と保証 |
| --- | --- |
| K10　時刻の正規化 | 入力は任意長の実在する `i64` 時刻列。空列は空列。先頭を 0 とし、各時刻は先頭との差を飽和減算し、下限を直前の値 + 1、上限を `i64::MAX − 残りの必要境界数` とする。逆行・重複・整数端でも全サンプルと排他的終端に 1 ns ずつ確保する。wire の 100,000 枚制限は viewport のみで使う。 |
| K10　終端とフレーム検索 | 空列の終端は 0、検索結果は `None`。終端は正の指定尺、直前との差、単独サンプルの fallback の順で選び、1 ns 以上にして末尾へ飽和加算する。整列済みの列では表示位置は「開始 ≤ t」の最後、inclusive OUT は「開始 < t」の最後。該当なしなら先頭、終端以降なら末尾。フレームの右境界は次の開始、なければ終端。 |
| K13　トリム | 任意長の `u64` 列で、先頭 0、狭義単調増加、末尾 < track end、かつ `IN < OUT ≤ track end` のときに限り成功する。結果は交差する全フレームを順番に各 1 回含む。各尺は元の表示区間と選択区間の交差長で正。累積尺は各切断点から IN を引いた値で、合計は厳密に OUT − IN。どの相対時刻でも IN を足した元映像と表示フレームが一致する。 |
| K13　量子化 | 正の尺・timescale に対して、総 ns が `u64` に収まることを検査する。`R(s) = floor((s × timescale + 500,000,000) / 1,000,000,000)`、総 tick の目標を `T = max(1, R(総 ns))` とする。`枚数 ≤ T ≤ u64::MAX` が必要。各累積境界は `R(累積 ns)` を「直前 + 1」から「T − 残り枚数」までに収めた値。各差分が `1..=u32::MAX` に入るときに限り出力し、合計は厳密に T。 |
| K25　オーバーレイ | 0 から、昇順で OUT 以下の画像・ジェスチャー境界を順に通り、OUT に必ず到達する。重複は 1 回。各前進幅は `min(目標 − 現位置, 2,147,483,647)`。全差分の和は OUT。符号付きで差分を読むプレーヤーにも収まり、最終 hold が `u32::MAX` より長くても切り捨てない。OUT = 0 は 0 だけを返す。 |

### 丸め誤差と表現限界

通常の最終丸め誤差は半 tick 以内。正の単一サンプルで丸め値が 0 の場合は 1 tick に引き上げるため、誤差は 1 tick 未満となる。途中では残りの各サンプルにも最低 1 tick を割り当てる。例えば `[1, 2998, 1] ns` を 1 MHz で出力すると `[1, 1, 1]` tick になる。各接頭辞の厳密な保証は表の境界式である。例えば 1 GHz の単一サンプルでは `u32::MAX` ns は表現でき、さらに 1 ns 長くなると `sample duration exceeds stts limit` を返す。

## 実装と証明の対応

| 本番の入口 | 検査できる契約 |
| --- | --- |
| `viewport_timestamps`・`normalized_timestamps`・`end_ns` | `normalized_entry` が各時刻を決め、`tail_duration` が最後の表示尺を決める。 |
| `frame_at_time_ns`・`out_time`・`out_frame` | `selected` が境界の等号を区別する。`lemma_display_monotone` は時刻を進めたときの表示順、`lemma_out_round_trip` はフレームから右境界への往復を保証する。 |
| `plan_time_range_trim`・`trim_intervals` | `track_ok` がタイムラインの妥当性を定め、`same_picture` が相対時刻と元映像のフレームを結ぶ。 |
| `quantize_durations_ns_to_ticks` | `ticks_fit` が成功の必要十分条件、`tick_boundary` が各累積時刻、`within_rounding_bound` が実時間との最終誤差を定める。 |
| `overlay_hold_end`・`overlay_boundaries` | `OverlayBoundaries::next_boundary` は 0、途中の境界、OUT を順に返す。出力のたびに残りの前進可能量が減り、加算した尺は終了時に OUT に一致する。 |

## 信頼境界

整数演算・探索・選択・量子化・境界の生成は [arb-verified の本番実装](../../core/crates/arb-verified/src/timeline.rs) を使用する。フレーム検索の順序は正規化した時刻列、または B-frame を除いた再生用の表示順から得る。オーバーレイでは焼き込み側が集めた有限個の時刻を配列に取り込み、長い hold の分割点は 1 件ずつ生成する。出力先のエラーを受けた時点で分割を終了する。Verus の計算モデルはメモリ確保が成功した場合を扱う。

`time_to_fraction`・`fraction_to_time` の浮動小数点による描画座標、OpenH264・VideoToolbox の復号／符号化、MP4 のバイト直列化、デバイスとプレーヤーの挙動は `arb-media` 側で扱う。既存の Kani 境界例・メディア統合試験と [非空虚性を確認する変異](mutants/timeline.json) を併用する。
