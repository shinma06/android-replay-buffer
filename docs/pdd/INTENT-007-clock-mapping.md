# INTENT-007: 端末時計の写像（boot epoch の取り込み・monotonic の写像・logcat 壁時刻の写像）

- 対象 / Target: `core/crates/arb-verified/src/clock.rs`
- 本番の呼び出し元: `core/crates/arb-core/src/time.rs`（`ClockTimeline` の取り込み・履歴の切り詰め・`map_device_monotonic`・`map_logcat_wall`、K22 の同期プローブ候補の比較）
- 関連する要求 / Related requirements: REQ-01、REQ-02、REQ-12、[SPEC-02「どの時刻を使うか」](../specs/SPEC-02-time-selection-bundle.md)
- ミュータント: [`mutants/clock.json`](mutants/clock.json)（149 体。時計写像の 145 体、K22 の候補選択の実装・契約・全域の計 4 体）

## 1. 目的 / Purpose

映像・音声・タップ・ログは、端末の monotonic 時刻か logcat ヘッダの壁時刻を持って届きます。保存とトリムの窓は boottime で決まるので、記録 1 件ごとに「boottime のどこか」を決める必要があります。結果は 3 種類です。

- `Anchored`: 中心 `boottime_ns` と誤差幅 `half_width_ns`。
- `Bounded`: 区間 `[min_boottime_ns, max_boottime_ns]` と理由。
- `Unanchored`: 位置を言えない。理由だけを返す。

この判定を 1 つの純粋な関数群に集め、任意の件数の triple（boottime・monotonic・realtime の同時標本）と全ての `i64`／`u64` 入力について証明します。本番の `ClockTimeline` は boot epoch を選んで値を受け渡すだけで、判定の写しを持ちません。

これがないと、次の不具合が有限件数の検査をすり抜けます。端末スリープをまたいで一直線に補間する、壁時計ジャンプの向こう側のログを手前に断定する、読み取り時刻より後ろにログを置く、履歴を切り詰めたあと古い添字でジャンプを探す、といったものです。Kani の K3 は、1〜3 個の triple で同じ入口を別のソルバーで照合します（X1）。

## 2. 不変条件 / Invariants

記号は次のとおりです。`sleep_offset = boottime − monotonic`（積算スリープ時間）、`wall_offset = realtime − boottime`。epoch は 1 つの boot の triple 列で、`wall_jump_indices` の要素 `j` は「triple `j` と `j + 1` の間で壁時計が跳んだ」を表します。区間（segment）は、ジャンプで区切った triple の連続範囲です。

| ID | 不変条件（自然文） | Verus での表現 | 範囲 |
| --- | --- | --- | --- |
| C-1 | 取り込みと履歴の切り詰めは epoch の形を保つ。両時計は非減少（`epoch_ok`）。ジャンプ添字は狭義単調増加で、どれも `j + 1 < 件数`（`jumps_ok`）。時計が逆行した triple は捨て、何も報告しない。スリープは `sleep_offset` の増分がしきい値**超**、壁時計ジャンプは `wall_offset` の変化の絶対値がしきい値**超**。切り詰めは、先頭の triple が消えたジャンプを忘れ、残りを消した件数だけ前にずらす | `ingest_step` の `ensures d == ingest_decision(..)`、`ingest_triple`・`drain_oldest`・`rebase_jumps` の `ensures`、`lemma_ingest_keeps_epoch`、`lemma_drain_keeps_epoch`。列を書き換える 2 つの入口の契約は `ingest_triple_contract`・`drain_oldest_contract` が全入力で言い直す（4 節）。本番の `Epoch` の型不変条件、`lemma_epoch_shape`、`lemma_rebase_result`、`live_history_contract` が、初期化・保持上限・並び順と重複数まで固定する | 任意長、全 `i64` × `u64` |
| C-2 | 全域と添字の安全。途中の計算は溢れず、範囲外の添字を読まない。monotonic の写像はどの列でも（順序が崩れた列でも）止まらない。logcat の写像は `jumps_ok` の下で止まらない。順序どおりの epoch では、二分探索の切れ目は 1 つに決まり、結果は時刻の関数になる | 公開実行関数は `map_logcat_wall` 以外に `requires` がない。`lemma_kernel_accepts_all_inputs`（`&mut` を取る 2 つの入口は、前提なしで呼ぶ `ingest_triple_contract`・`drain_oldest_contract`）、`lemma_cut_unique`、`lemma_monotonic_unique`。和と差は `i128` で取り、Verus の算術オーバーフロー検査と添字検査を通る | 任意長、全入力 |
| C-3 | `Bounded` は常に `min ≤ max` | `lemma_map_monotonic_result`、`lemma_map_logcat_result`（`Bounded` を返す 6 か所すべて） | 任意長、全入力 |
| C-4 | 対の内側の `Anchored`。時刻 `m` を囲む対 `(i, i + 1)` があり、`sleep_offset` の増分がしきい値以下なら、中心は `m + sleep_offset(i)`、誤差幅は対の両端のオフセット差の絶対値（順序が崩れた入力では `u64::MAX` で飽和）。順序どおりの epoch では区間 `[中心 − 幅, 中心 + 幅]` は、対のどちらのオフセットで写像した値も含む（オフセットが増えた場合も減った場合も）。増分がしきい値超なら `Bounded [m + sleep_offset(i), m + sleep_offset(i + 1)]`（`DeviceSleepSpanned`） | `lemma_map_monotonic_result` の `Anchored`・`DeviceSleepSpanned` の節、`lemma_bracket_placement`、生の時計値から幅と両端を求める `lemma_selected_mono_pair` | 任意長、全入力 |
| C-5 | 順序（発見 F1、3 節）。同じ epoch で `m1 ≤ m2` がどちらも `Anchored`（中心 `b1`・`b2`、`m1` の誤差幅 `hw1`）なら、常に `b1 − hw1 ≤ b2`。`m1` を囲む対で `sleep_offset` が減っていなければ `b1 ≤ b2`。同じ対に入る 2 点は `b2 − b1 = m2 − m1` で、誤差幅も等しい | `lemma_monotonic_order`、`lemma_monotonic_order_exact`、`lemma_monotonic_same_bracket` | 任意長（`epoch_ok` の下） |
| C-6 | 対の外側。最も近い triple までの monotonic 距離がアンカー寿命**超**なら `Unanchored`（`ClockSyncStale`）。寿命以内で最後の triple 以降なら `Bounded [m + sleep_offset(最後), i64::MAX]`。先頭より前なら、先頭のオフセットが 0 以上のときだけ `Bounded [m, m + sleep_offset(先頭)]`。点には決して外挿しない | `lemma_map_monotonic_result` の `UnbracketedMonotonicExtrapolation`・`ClockSyncStale` の節と `lemma_outside_mono_epoch` | 任意長、全入力 |
| C-7 | triple が 1 個なら、`Anchored` になるのは標本時刻ちょうどだけで、中心はその boottime、誤差幅は 0。triple が 0 個なら `Unanchored`（`NoClockAnchor`） | `lemma_map_monotonic_result` の先頭 2 行と `Anchored` の節 | 全入力 |
| C-8 | 因果の上限。読み取り時刻 `r` があるとき、`Anchored` の中心は `r + 壁時計ジャンプしきい値` 以下、`Bounded` の上端はちょうど `r`。ジャンプの最中（閉区間 `[boottime(j), boottime(j + 1)]`）に読んだ行は必ず `Bounded [i64::MIN, r]`（`DeviceWallJumpSpanned`）で、下端を作らない | `lemma_map_logcat_result` | 任意長、`jumps_ok` を満たすすべての入力 |
| C-9 | ジャンプのない epoch で、壁時刻を囲む最初の対による `Anchored`。対の両端の `wall_offset` で写像した 2 つの boottime を `boot_min ≤ boot_max` とすると、中心は `boot_min + floor(幅 / 2)`、誤差幅は `ceil(幅 / 2)`。`中心 + 誤差幅 = boot_max`、`boot_min − 1 ≤ 中心 − 誤差幅 ≤ boot_min` なので、区間は `[boot_min, boot_max]` を含む。誤差幅は飽和しない。囲む対がなければ壁時刻が最も近い triple（同距離なら最初）で写像し、誤差幅は区間内の隣とのオフセット差の大きい方 | `lemma_bracket_fix`、`lemma_logcat_stable_bracket`、`lemma_logcat_stable_nearest`、`lemma_first_wall_bracket`、`lemma_nearest_segment_fix`、`lemma_stable_logcat_cases` | 任意長、全入力 |
| C-10 | 候補の絞り込み。ジャンプがある epoch では、区間ごとの推定のうち「その区間の `[先頭の boottime − 寿命, 末尾の boottime + 寿命]` に入り、読み取りの上限を守る」ものだけが候補になる。`Anchored` は候補がちょうど 1 区間のときだけで、読み取りがそのジャンプの始まり以降なのに候補がジャンプより前にある場合（jump をまたぐ）は `Anchored` にしない。読み取りなしの `Bounded` は 2 つ以上の候補の包（最小と最大）で、全区間の候補を含む | `lemma_logcat_anchor_single_segment`、`lemma_logcat_ambiguous_bound`、`lemma_segment_candidate_cases`、`lemma_candidates_per_segment`、`lemma_lone_logcat_candidate`、`lemma_ambiguous_logcat_cases` | 任意長、`jumps_ok` を満たすすべての入力 |

配置関数の事後条件と、呼び出し側に渡る結果を分けて検証します。C-4 と C-6 の定理は、順序どおりの epoch の生の時計値から成功・失敗の両方、誤差幅、境界外の理由を決めます。C-8〜C-10 はジャンプの閉区間、区間の両端、読み取り上限、候補の個数と順序を別々の定理で固定します。`lemma_wall_jump_tests` は判定を生の時刻の不等式で言い直します。具体例では F1 の逆転、壁時計の巻き戻り、複数候補を確かめます。

## 3. エッジケースの判断 / Edge-case decisions

### 発見 F1: `Anchored` の中心は無条件には順序を保たない

拡張集合の Kani ハーネス（`k3_map_device_monotonic_monotone_on_two_triples`）は、triple 2 個で「同じ epoch の `Anchored` は `m1 ≤ m2` なら `b1 ≤ b2`」を検査していました。対が 1 つなら正しい主張です。これを任意長の定理にすると、3 個以上では**成り立ちません**。

反例（`example_f1_offset_jitter`、単体テスト `offset_jitter_steps_back_within_the_earlier_half_width`）:

| triple | boottime | monotonic | `sleep_offset` |
| --- | --- | --- | --- |
| 0 | 0 | 0 | 0 |
| 1 | 10 | 20 | −10 |
| 2 | 40 | 40 | 0 |

`m = 19` は対 (0, 1) に入り `Anchored { 19, 幅 10 }`。`m = 21` は対 (1, 2) に入り `Anchored { 11, 幅 10 }`。後の時刻の中心（11）が、前の時刻の中心（19）より手前に出ます。3 つの時計を完全に同時には読めないため、標本のゆらぎで `sleep_offset` が見かけ上減ることがあり、実機でも起こり得ます。

- **挙動は変えていません**。本番の写像は以前から同じ値を返しています。変えたのは主張です。
- **正しい上界**は C-5 です。中心の逆転は、前の時刻の誤差幅 `hw1` を超えません（`b1 − hw1 ≤ b2`）。誤差幅は元から「対の両端のオフセット差」として開示しているので、逆転は申告済みの不確かさの内側に収まります。上の反例では `19 − 10 = 9 ≤ 11`。
- 誤った主張（無条件の `b1 ≤ b2`）は証明できないことを、ミュータント `clock-p01-f1-unconditional-order`・`clock-p02-f1-unconditional-order-on-cuts` で固定しました。
- 2 個の triple での Kani ハーネス（`k3_slice_map_monotonic_monotone_on_two_ingest_ordered_triples`）は正しい主張のまま必須集合に残ります。

### その他の判断

| 入力・状態 | 判断 | 理由（本番の挙動との差） |
| --- | --- | --- |
| スリープ・壁時計ジャンプ・アンカー寿命のしきい値ちょうど | スリープでもジャンプでも stale でもない（3 つとも**超**で判定） | SPEC-02 と同じ。差なし |
| 時計が逆行した triple | 捨てる。イベントを出さず、状態を変えない | 差なし |
| epoch の最初の triple | 受け入れる。スリープ・ジャンプは報告せず、差分は 0 | 差なし |
| 時刻が triple `i` の monotonic と同じ（`i ≥ 1`、手前の triple はそれより前） | 1 つ前の対 `(i − 1, i)` に入り、中心は `m + sleep_offset(i − 1)`。epoch の先頭の triple と同じ時刻だけは最初の対 | 標準の `partition_point(< m).max(1)` と同じ。差なし。C-5 の「同じ対」の定理はこの境界を前提に書いている |
| スリープをまたぐ対で、区間の端が逆転する・`i64` に収まらない | 起きない。対が `m` を囲むなら `boottime(i) ≤ m + sleep_offset(i) < m + sleep_offset(i + 1) ≤ boottime(i + 1)` | 以前あった端の入れ替えと `Unanchored`（`DeviceSleepSpanned`）への退避は到達しない分岐だったため、移管時に除いた。挙動の差なし |
| `Anchored` の中心が `i64` に収まらない | `Unanchored`（`NoClockAnchor`） | 差なし。boottime が `i64` の上端（約 292 年分の ns）に近く、対の中で `sleep_offset` が減った場合にしか起きない |
| 誤差幅が `u64` に収まらない | `u64::MAX` で止める | 差なし。順序どおりの epoch の monotonic 写像と、対による logcat 写像（C-9）では起きない |
| 先頭より前で、先頭の `sleep_offset` が負 | `Unanchored`（`UnbracketedMonotonicExtrapolation`） | 差なし。`[m, m + offset]` が逆転するため（C-3） |
| 対の外側で、区間の端 `m + sleep_offset` が `i64` に収まらない | `Unanchored`（`UnbracketedMonotonicExtrapolation`） | 差なし |
| 順序が崩れた列（C-1 により本番では到達しない） | 止まらない。標準の `partition_point` と同じ順に探り、返す切れ目は `mono_cut` を満たす | 意味は保証しない（4 節）。Kani の `no_panic` ハーネスが任意の triple で同じ入口を通す |
| triple が 0 個 | `Unanchored`（`NoClockAnchor`） | 差なし |
| 壁時刻を囲む対が複数ある | 最初の対を使う | 差なし |
| 対の壁時計が逆向き（しきい値以下の巻き戻り） | 囲みとして扱う | 差なし。`example_logcat_stable` の `backwards` |
| 対の中点が `i64` に収まらない | 読み取り時刻があっても `Unanchored`（`NoClockAnchor`） | 差なし（`lemma_logcat_stable_bracket` の最後の行） |
| 最も近い triple が複数（壁時刻の距離が同じ） | 最初の triple | 標準の `min_by_key` と同じ。差なし |
| 推定が寿命より遠い（ジャンプなし） | 読み取りがあれば `Bounded [i64::MIN, r]`（`ClockSyncStale`）、なければ `Unanchored`（`ClockSyncStale`） | 差なし。遅れて届いた行は読み取りより前に書かれている |
| 推定が `r + しきい値` を超える（ジャンプなし） | `Bounded [i64::MIN, r]`（`DeviceWallJumpSpanned`） | 差なし |
| 候補が 1 つで、jump をまたぐ | `Bounded [i64::MIN, r]`。下端を作らない | 差なし。行は jump の前後どちらでもあり得る |
| 候補が 2 つ以上 | 読み取りがあれば `Bounded [r 以下の最小の候補（なければ i64::MIN）, r]`、なければ `Bounded [最小, 最大]` | 差なし |
| 候補が 0（ジャンプあり） | 読み取りがあれば `Bounded [i64::MIN, r]`、なければ `Unanchored`（`DeviceWallJumpSpanned`） | 差なし |
| 切り詰める件数が保持数以上 | 全部捨て、ジャンプ添字も空にする | 差なし。本番は上限 `CAP` を超えたときに `CAP / 2` 件だけ捨てる |

## 4. 信頼境界 / Trusted boundary

このカーネルが証明に含めない部分は次のとおりです。

- **boot epoch の選択**。`ClockTimeline` が `epochs.get(boot_id)` で epoch を選び、その `triples`・`wall_jump_indices` をカーネルに渡すこと（[TCB-15](../proofs/tcb-axioms.md)）。`current_boot_id` の更新、不連続イベントの組み立て、`delta_ns` の `i64` への変換も呼び出し側です。
- **値の受け渡し**。`DeviceClockTriple::readings`、`ClockTimelineConfig::kernel`、結果を `TimeAlignment` に写す `lift_placement`・`lift_reason`。判定を持たず、変種の対応は網羅的な `match` です。Kani の K3 と `time` の単体テストが実ラッパ経由で照合します。
- **時計の読み取り**。3 つの時計を端末が同時に読むこと、`boottime − monotonic` が積算スリープ時間で減らないこと。カーネルは受け取った整数の算術だけを証明します。F1 は、この仮定が標本のゆらぎで崩れても誤差幅の内側に収まることを示します。
- **PC との同期**。標本の取得とずれの計算は K22 の Rust・Kani 側が担当します。`best_sync_probe_offset` は得られた候補の比較を `prefer_probe` に委譲します。
- **メモリ確保**。`Vec` の `push`・`split_off` の失敗。

`requires` を持つ公開実行関数は `map_logcat_wall` だけで、前提は `jumps_ok`（ジャンプ添字が狭義単調増加で `j + 1 < 件数`）です。区間を切り出す添字の安全に使います。呼び出し側がこれを満たす根拠は次の 3 点です。

1. `BootEpochState` が持つ `clock::Epoch` は空で始まります。両時計の非減少とジャンプ添字の整合は Verus の型不変条件です。型の構築と複製にもこの条件が課されます。
2. `ingest_epoch` は `ingest_triple` の遷移を適用します。`bound_epoch_history` は上限ちょうどまで全件を残し、超えると上限の半分を捨てます。`live_history_contract` が元の列に対する結果を照合します。`lemma_rebase_result` は生の添字列について、残る値の順序・重複数と移動量を固定します。
3. 2 つの `Vec` はカーネルの非公開フィールドです。`epoch_slices` は同じ epoch の読み取り専用スライスを組で返し、要素をコピーしません。型不変条件が、返す組の `epoch_ok`・`jumps_ok` を保証します。RS-7 は、取り込み、切り詰め、2 つの写像の各入口が対応する関数を呼ぶことを検査します。

TCB-15 に残るのは、`epochs.get(boot_id)` が指定した boot の epoch を選ぶことです。

## 5. ミューテーション非空虚一覧 / Mutation non-vacuity

時計写像の 145 体と候補選択の 4 体が検証エラーで落ちます（`pdd-check.py --verify --mutations`）。資源上限（rlimit）だけで落ちるものはありません。`e` は実装の一か所を壊すもの（58 体、witness はその実行関数）、`s` は仕様関数・定理の語・入口の契約を緩めるもの（57 体、witness は呼び出し側向けの定理・具体例・契約の言い直し）、`p` は定理の結論を強める・前提を外す・入口に前提を足すもの（18 体、witness はその定理か契約の言い直し）です。`a` は独立監査で追加した回帰 12 体です。

| ミュータント ID | 壊す箇所 | 落ちる不変条件（落ちる場所） |
| --- | --- | --- |
| `clock-e01`〜`e04` | `ingest_step`: 逆行の受け入れ（monotonic・boottime）、スリープしきい値の包含、差分の向き | C-1 |
| `clock-e05`・`e06` | `wall_jump_between`: 巻き戻りの見落とし、しきい値の包含 | C-1 |
| `clock-e07`〜`e09` | `ingest_triple`: 添字のずれ、捨てるべき triple の保存、ジャンプの記録漏れ | C-1 |
| `clock-e10`〜`e12` | `rebase_jumps`・`drain_oldest`: 境界のジャンプを忘れる、古い添字を残す、保持数以上で何も捨てない | C-1 |
| `clock-e13`・`e14` | `lower_bound_monotonic`: 比較を `<=` にする、最後の比較を捨てる | C-2 |
| `clock-e15`〜`e20` | `map_monotonic` の対の判定と `place_in_bracket`: 先頭の除外、しきい値の包含、後ろ側のオフセット、誤差幅 0・半分、スリープ区間の上端 | C-3・C-4 |
| `clock-e21`〜`e26` | 単一 triple の断定、寿命の包含、最小距離、`bound_unbracketed` の上端・負のオフセット・境界 | C-3・C-6・C-7 |
| `clock-e27`〜`e36` | `brackets_wall`・`fix_in_bracket`・`fix_at_nearest`・`fix_in_segment`: 片向きの囲み、中点の切り上げ、誤差幅の切り捨て、遠い側の距離、符号、同距離の選び方、隣との差、区間外の隣、先頭の triple、最後の対 | C-9 |
| `clock-e37`〜`e40` | `respects_read_ceiling`・`place_in_stable_epoch`: 許容幅、寿命の包含、stale の下端、上限の無視 | C-8 |
| `clock-e41`〜`e49` | `read_inside_jump`・`candidate_spans_jump`・`candidate_in_range`・`collect_candidates`: 開区間、最初のジャンプだけ、またぎ判定の条件、窓の余白・上端、上限の無視、最後の区間、ジャンプの向こうの triple | C-8・C-10 |
| `clock-e50`〜`e54` | `lowest_boottime_until`・`highest_boottime`・`degrade_ambiguous`: 上限の無視、最大・最小の取り違え、候補 1 つでの下端、上端 | C-3・C-8・C-10 |
| `clock-e55`〜`e58` | `map_logcat_wall` の分岐: ジャンプ中の下端、またぎの無視、複数候補の断定、ジャンプの無視 | C-8・C-10 |
| `clock-s01`〜`s04` | 仕様 `epoch_ok`・`jumps_ok`: 片方の時計、最後の添字、重複 | C-1（`example_epoch_invariants`） |
| `clock-s05`〜`s11` | 仕様 `ingest_decision`・`wall_jumped`・`ingested_jumps`・`rebased_jumps`・`drained_triples` | C-1（`lemma_ingest_keeps_epoch`、`example_ingest`、`example_drain`） |
| `clock-s12` | 仕様 `mono_cut` を緩める | C-2（`lemma_cut_unique`） |
| `clock-s13`〜`s20` | 仕様 `bracket_placement`・`monotonic_at`・`nearest_mono_distance`・`unbracketed_placement` | C-3・C-4・C-6・C-7（`example_f1_offset_jitter`、`example_monotonic_mapping`、`lemma_map_monotonic_result`） |
| `clock-s21`〜`s27` | 仕様 `wall_brackets`・`bracket_fix`・`nearest_wall_index`・`nearest_fix` | C-9（`example_logcat_stable`、`lemma_bracket_fix`、`lemma_nearest_wall_index`、`lemma_logcat_stable_nearest`） |
| `clock-s28`〜`s31`、`s44` | 仕様 `under_read_ceiling`・`stable_placement` | C-8（`lemma_map_logcat_result`、`example_logcat_stable`） |
| `clock-s32`〜`s43` | 仕様 `read_in_jump`・`spans_jump`・`segment_start`・`segment_end`・`range_candidate`・`logcat_placement`・`degraded_placement`・`lowest_until` | C-8・C-10（`example_logcat_jump_forward`、`example_logcat_jump_rollback`、`example_logcat_rollback_before_both`、`lemma_logcat_anchor_single_segment`、`lemma_map_logcat_result`） |
| `clock-p01`・`p02` | **F1 の過大主張**。順序の定理の結論を無条件の `b1 ≤ b2` にする | C-5（`lemma_monotonic_order`、`lemma_order_at`） |
| `clock-p03`〜`p05` | C-5 の前提（`epoch_ok`、オフセットが減らない、対の先頭の扱い）を 1 つずつ外す | C-5 |
| `clock-p06`〜`p08` | 誤差幅の半分で覆える、対の推定はちょうど対称、`Anchored` は読み取りより後ろに出ない、と主張する | C-4・C-9・C-8 |
| `clock-p09`・`p10` | 取り込み前の順序を仮定しない、切り詰め後も元の添字のままで形を満たすと主張する | C-1 |
| `clock-p11`〜`p13` | triple 1 個で任意の時刻を断定、読み取りなしの `Bounded` の条件を反転、`Bounded` の上端が読み取りより後ろ | C-7・C-10・C-8 |
| `clock-s45`〜`s48` | 定理の語 `between`（両方の順を同時に要求、端を除く）・`mono_brackets`（epoch の外の添字、対の終わりを見ない） | C-4・C-5（`example_f1_offset_jitter`） |
| `clock-s49`〜`s53` | `ingest_triple` の契約から節を 1 つずつ外す（判定、追加される triple、ジャンプの記録、形の保存）、短い履歴に限る | C-1・C-2（`ingest_triple_contract`） |
| `clock-s54`〜`s57` | `drain_oldest` の契約から節を 1 つずつ外す（残る triple、ずらした添字、形の保存）、件数が保持数より少ない場合に限る | C-1・C-2（`drain_oldest_contract`） |
| `clock-p14`・`p15` | `ingest_triple`・`drain_oldest` に前提を足す | C-2（`ingest_triple_contract`、`drain_oldest_contract`） |
| `clock-p16`〜`p18` | 契約の言い直しの過大主張: boottime の逆行を受け入れる、巻き戻りは jump でない、捨てた triple から始まる jump も残る | C-1 |
| `clock-a01`〜`a06` | 実装と仕様を同時に変更すると旧証明を通過した 6 例。正の変化での幅 +1、外挿不能の理由、寿命ちょうど、最小時刻のジャンプ、最大時刻の候補除外・またぎ無視 | C-4・C-6・C-8〜C-10。定例ゲートは対応する仕様変更を独立した定理だけで検査する |
| `clock-a07`〜`a09` | 上限ちょうどで切り詰める、1 件余分に捨てる、保持後の triple 列の契約を外す | C-1（`bound_epoch_history`・`live_history_contract`） |
| `clock-a10`〜`a12` | 単独候補を抑止、最近傍の幅を拡大、21 区間目からの候補を捨てる | C-9・C-10 |

監査前の版については、手書きのミュータントとは別に、機械的な 2 種類の単一箇所掃引を確認に使いました（コミットしていません）。(1) 仕様関数と実行コードの比較・加減・論理演算子・定数を 1 か所ずつ入れ替える（`clock` 608 か所、`stride` 30 か所）。(2) 仕様関数の連言、全関数の `requires`、実行関数の `ensures` を 1 節ずつ外す。生き残りは次の等価な書き換えだけです。

- **同値の比較**。最小・最大・絶対値・飽和の境界（`a <= b` と `a < b` で同じ値を返す）。`magnitude`・`saturated`・`bracket_fix`・`nearest_fix`・`lowest_until`・`highest`・`nearest_mono_distance` と、対応する実行関数。
- **`max(cut, 1)` の書き方**。`monotonic_at`・`map_monotonic`・`bracket_index` の `cut < 1`。
- **反射的な範囲**。`epoch_ok` の `i <= j`（`i == j` は自明）、`drained_triples`・`drain_oldest` の `count < len`（`count == len` で `skip` は空の列）。
- **到達しない入力**。`segment_fix` の `lo > hi`、`segment_start` の負の区間番号、`fix_in_segment` の `lo > hi`（前提 `lo <= hi`）。

## 6. レビューチェックリスト

- [ ] 2 節の自然文が、`clock.rs` の `ensures`・`lemma_*` と同じ意味になっている
- [ ] 3 節の F1（主張の訂正、挙動は不変）を受け入れる
- [ ] 4 節の `map_logcat_wall` の前提 `jumps_ok` と、呼び出し側がそれを満たす根拠を受け入れる
- [ ] 全ミュータントが killed（`pdd-check.py --verify --mutations`）
- [ ] `verus!` の外に本番コードがない（`pdd-check.py --static-only`）
- [ ] `time.rs` がカーネルを呼び、オフセット算術・monotonic をキーにした二分探索・epoch の列の直接変更を持たない（`check-architecture.py` の RS-7）
- [ ] K3 の必須 Kani 15 本（写像のスライス層 13 本、同期と同一 boot の時間差 2 本）が通る（`core/scripts/pdd-kani.sh arb-core --harness k3_`）

K22 の候補比較は `prefer_probe` に集約する。不確かさ昇順・標本時刻降順・ずれ昇順の厳密全順序（`lemma_probe_order`）と優先順位（`example_probe_priority`）・同点選択（`lemma_probe_tie`）・全域性（`lemma_kernel_accepts_all_inputs`）を 4 体の変異で確認する。
