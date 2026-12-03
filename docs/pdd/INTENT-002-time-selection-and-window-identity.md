# INTENT-002: 時刻の三値選別と保存・トリム窓の同一性

- 対象 / Target: `core/crates/arb-verified/src/select.rs`
- 本番の呼び出し元: `core/crates/arb-core/src/selection.rs`、`core/crates/arb-core/src/save_window.rs`、`core/crates/arbd/src/trim_range.rs`
- 関連する要求 / Related requirements: REQ-01、REQ-02、[SPEC-02「保存窓と三値選別」](../specs/SPEC-02-time-selection-bundle.md)
- ミュータント: [`mutants/select.json`](mutants/select.json)（50 体）

## 1. 目的 / Purpose

保存とトリムは、記録 1 件ごとに「主タイムラインに入れる・隔離する・上限で打ち切る・除外する」を決めます。この判定を 1 つの純粋な関数群に集め、全ての `i64`／`u64`／`usize` 入力と任意の件数について証明します。本番の保存・トリム・実時間トリム窓の導出は、この関数を直接呼びます。判定の写しは本番側にありません。

これがないと、境界 1 ns の取り違えが有限件数の検査をすり抜けます。たとえば、トリガー時刻ちょうどの事象が保存から落ちる、窓の外の古いログが混ざる、再トリムで隔離した記録が黙って消える、といった不具合です。Kani は引き続き K1 の単一記録と K24 の算術を照合し、K2 の複数件の検査は最大 3 件です。

## 2. 不変条件 / Invariants

窓は時刻の閉区間 `[lo, hi]` です。端点は保存された順序に関係なく小さい方を `lo` とします。記録の `boot_id` は、呼び出し側が「窓と同じ boot か」の真偽値 `same_boot` に変えてから渡します。

### 分類（記録 1 件）

| ID | 不変条件（自然文） | Verus での表現 | 範囲 |
| --- | --- | --- | --- |
| C1 | 時刻規則。同じ boot の `Anchored` は、誤差区間 `[t − h, t + h]` が窓と 1 点でも重なれば確定（`InRange`）、重ならなければ窓外（`OutOfRange`）。同じ boot の `Bounded` は、区間全体が窓に入れば確定、1 点も重ならなければ窓外、それ以外は不確実（`UncertainPartial`） | `classify_alignment` の `ensures m == spec_classify_alignment(..)`。仕様は点の集合で定義（`spec_meets` は「共有点がある」、`spec_within` は「全ての点が入る」）し、`lemma_classify_alignment_by_comparison` で比較式（K1 の参照実装と同じ形）と同値を示す | 全 `i64` × `u64` |
| C2 | 記録の規則。保存窓・実時間トリム（`RealElapsed`）では、同じ boot の `Anchored` は中心 `t` が窓内のときだけ確定。フレーム指定トリム（`FrameRange`）でフレーム番号を持つ記録は、同じ boot なら `IN ≤ 番号 ≤ OUT` だけで決まる | `classify_record` の `ensures m == spec_classify_record(..)`、`lemma_real_elapsed_anchored_is_centre_test` | 全入力 |
| C3 | 不確実は安全側。別 boot と `Unanchored` は、どの窓でも必ず `UncertainProximity`。確定にも窓外にもならない | `lemma_other_boot_is_always_uncertain` | 全入力 |
| C4 | 4 つの結果は排他的で、どの入力にも必ず 1 つが決まる | 関数に `requires` がないこと（全域）と、C1 の比較式との同値 | 全入力 |
| C5 | 単調性。窓を広げても確定は降格せず、窓を狭めても窓外は昇格しない。`RealElapsed` の中心規則と `FrameRange` の番号規則を含む | `lemma_classify_record_monotone`、`lemma_classify_alignment_monotone` | 全入力 |
| C6 | 窓の端点を入れ替えても、`Bounded` の両端を入れ替えても結果は変わらない | `lemma_endpoint_swap_invariant` | 全入力 |
| C7 | 途中の計算は溢れない | 実行コードは `i128` で和を取り、Verus の算術オーバーフロー検査を前提条件なしで通る | 全入力 |

### 分割（任意の件数）

`partition(prior, main, prior_truncated, 窓, 方針)` は、既存サイドカー `prior` と候補 `main` の全記録に、入力順のまま 1 件ずつ判定（`Main`・`Quarantine`・`Truncated`・`Excluded`）を返します。保存は `prior` が空の場合です。

| ID | 不変条件（自然文） | Verus での表現 | 範囲 |
| --- | --- | --- | --- |
| P1 | 件数保存則。確定 + 隔離 + 打ち切り + 除外 = 入力件数。黙って消える記録はなく、件数のカウンタは回り込まない | `partition` の `ensures`、`lemma_count_conservation` | 任意長 |
| P2 | 完全フィルタ一致。確定の出力は、`main` を「分類が `InRange`」で絞った部分列と、順序まで一致する | `lemma_main_is_exact_filter`（`Seq::filter` との等式） | 任意長 |
| P3 | 既存サイドカーの保全。`prior` の記録は時刻で分類しない（読むのはサイズだけ）。確定にも除外にもならず、`main` より先に上限を使う | `lemma_prior_only_bytes_matter`、`lemma_prior_is_quarantined_or_truncated`、`spec_items` の順序 | 任意長 |
| P4 | 受信近傍。不確実な記録は、PC 受信時刻が `[受信始端 − margin, 受信終端 + margin]` にあるときだけ隔離候補になり、外なら除外 | `lemma_main_decision_by_membership`、`route_record` の `ensures` | 任意長、全 `i64` × `u64` |
| P5 | 先着順の上限。隔離候補を入力順に、件数上限とバイト上限の両方に収まる限り収容する。上限は常に守られ、収まる候補を打ち切らない | `lemma_greedy_cap_exact`、`lemma_kept_within_caps`、`partition` の `ensures`（`quarantine_kept <= max_records`、`quarantine_bytes <= max_bytes`） | 任意長 |
| P6 | 保存 = 空サイドカーのトリム。同じ入力なら結果は 1 つに決まり、保存とトリムで食い違わない | `lemma_partition_deterministic`、`lemma_save_is_trim_with_empty_sidecar`。本番の `select_records` は `select_for_trim_with_truncated(記録, [], 0, ..)` そのもの | 任意長 |
| P7 | 全範囲再トリムの無損失。ある窓での結果（確定列と隔離列）を、「確定記録を保つ」窓・同じ方針でもう一度分割すると、確定列・隔離列・隔離の占有・打ち切り累計が変わらず、新たな打ち切りと除外は 0 件 | `lemma_full_range_retrim_lossless`、`lemma_retrim_outputs_identical`。前提 `spec_keeps_confirmed` の十分条件は `lemma_containing_window_keeps_confirmed`（同じ種類の窓で W_trim ⊇ W_save）と `lemma_frame_trim_of_save_keeps_confirmed`（保存物のフレーム指定トリム） | 任意長 |

### 保存窓・アンカー・ドレイン

| ID | 不変条件（自然文） | Verus での表現 | 範囲 |
| --- | --- | --- | --- |
| W1 | 保存窓は `[max(T − D, i64::MIN), T]`。始端 ≤ 終端 | `save_window_bounds` の `ensures` | 全 `i64` × `u64` |
| W2 | 窓の終端（アンカー）。取得中はホスト時刻と観測時刻の遅い方で、ホスト時刻について単調。どちらもなければ保持終端。停止中は保持終端とホスト時刻の早い方で、経過時間は `i64::MAX` ns で止める。拠り所が何もなければ窓を作らない | `resolve_anchor` の `ensures anchor == spec_resolve_anchor(..)`、`lemma_anchor_properties`（K24 の表明と同じ内容） | 全入力 |
| W3 | 境界ドレイン。ハートビートがトリガー時刻以上なら完了。そうでなく経過がタイムアウト以上なら末尾未確認。それ以外は待機。3 状態は排他的 | `evaluate_stream_drain` の 3 本の `ensures`（それぞれ必要十分） | 全入力 |

### 実時間トリムの閉区間

| ID | 不変条件（自然文） | Verus での表現 | 範囲 |
| --- | --- | --- | --- |
| T1 | メディア上の半開区間 `[IN, OUT)` を端末時刻の閉区間に写すと、ちょうど `[先頭フレーム時刻 + (IN − 先頭 PTS), 末尾フレーム時刻 + (OUT − 1 − 末尾 PTS)]`。最後の対象 ns は `OUT − 1`。フレーム時刻がメディア時刻と同じ速さで進むなら、窓の長さは `OUT − IN` ns | `realtime_closed_window` の `ensures`（数学的整数での等式）、`lemma_closed_window_keeps_duration` | 全 `i64` × `u64` |
| T2 | `IN ≥ OUT` はエラー。端点が `i64` に収まらなければエラー。飽和した値は返さない | 同じ `ensures`（`Err(EmptyRange)`・`Err(Overflow)`） | 全入力 |

## 3. エッジケースの判断 / Edge-case decisions

| 入力・状態 | 判断 | 理由（本番の挙動との差） |
| --- | --- | --- |
| 保存窓の始端 `T − D` が `i64::MIN` を下回る | `i64::MIN` で止める | K24 と同じ。差なし |
| 保存秒数が 0 | 1 秒として扱う | 呼び出し側（`arbd` の保存経路の `duration_sec.max(1)`）が行う。カーネルは受け取った `duration_ns` をそのまま使う。差なし |
| 実時間トリム窓の端点が `i64` に収まらない | エラーを返す（RPC では `InvalidParams`、-32602） | **変更あり**。従来は `saturating_add` で黙って `i64::MAX`／`i64::MIN` に丸めていた。端末時刻の軸と PC 受信時刻の軸の両方に適用する。フレーム時刻が約 292 年分の ns に達しない限り起きない |
| 半開区間が空（`IN ≥ OUT`） | `Err(EmptyRange)` | 閉区間にすると端点が逆転するため。本番では `time_pair` とトリム計画が先に拒否する |
| 窓の端点が逆順、`Bounded` の両端が逆順 | 入れ替えて同じ区間として扱う | 従来どおり（C6） |
| `half_width_ns = u64::MAX`、中心が `i64::MIN`／`i64::MAX` | `i128` で厳密に判定 | 従来どおり（C7） |
| フレーム番号を持つ記録 × `RealElapsed` 窓、番号を持たない記録 × `FrameRange` 窓 | 時刻で選別する | 従来どおり。`FrameRange` 窓の時刻規則には中心の制限がない（C1 のまま） |
| 隔離のバイト和が `usize` を超える | 数学的な和で比べ、「収まらない」と判定 | **微差あり**。従来は飽和加算だったため、`max_unanchored_bytes == usize::MAX` かつ和が `usize` を超える場合に限り「収まる」と判定し、バイト数を `usize::MAX` と記録していた。実データでは到達しない |
| 打ち切り累計（元バンドルの件数 + 今回の件数）が `usize` を超える | `usize::MAX` で止める | 従来の飽和加算と同じ。今回の件数そのもの（`newly_truncated`）は常に厳密 |
| 停止中で保持終端がホスト時刻より後 | アンカーはホスト時刻、経過 0 | K24 と同じ |
| 停止中でホスト時刻がない | 保持終端をそのまま使い、経過は「不明」 | K24 と同じ |

## 4. 信頼境界 / Trusted boundary

このカーネルが証明に含めない部分は次のとおりです。

- **OS 時計の読み取り**。ホスト時刻・観測時刻・ハートビートの値が正しいこと。
- **時刻合わせ**。`ClockTimeline` が記録に付ける `TimeAlignment` の正しさ（K3 の切片検査と TCB-15）。
- **`boot_id` の文字列比較**。`selection.rs` の `align_meta` が `boot_id == window.boot_id()` を真偽値 1 つにする。
- **ADB の取得・再配信**、ドレイン水位の観測。
- **serde JSON 互換**。公開型（`WindowSpec`・`Membership`・`DrainOutcome`・`SaveWindowAnchor`）は `arb-core` に残した。カーネルの値との対応は網羅的な `match` で、変種を足すとコンパイルが止まる。
- **呼び出し側の受け渡し**。記録を `RecMeta` に写す処理、既存サイドカーを先に入力を 1 件ずつ渡し、返った判定に従って記録を `main`／`unanchored` に振り分けるループ（`partition_with`）、`TrimRange` からカーネルへの引数。判定を持たない受け渡しだが、Verus の証明の外にある。K2 のスライス検査（参照実装との差分検査）と既存の結合試験・proptest が見ている。
- **対象外の導出**。フレームから窓を作る `WindowSpec::from_frame_indices`、複数ストリームで隔離予算を差し引く `SelectionPolicy::after_quarantine`、タップの端点補間（`clip_tap`）。

公開実行関数は全域です。`lemma_kernel_accepts_all_inputs` は各関数の呼び出し前提が全入力で成立することを検査します。条件付き定理の前提は各補題の `requires` にあります。

**P7 の前提は本番では保証していません。** P7 は「トリム窓が確定記録を保つなら無損失」という条件付きの定理です。本番のフレーム指定トリムの窓は先頭・末尾フレームの時刻から作るため、保存窓 `[T − D, T]` より狭くなり得ます（最終フレームより後に起きたログは、全範囲を指定しても窓外になる）。この場合も P1〜P6 は成り立ち、記録は「除外」として数えられます。範囲を省略した場合は動画全体の実時間窓を T1 で求めるため、最終画像の表示中に起きた確定ログも含みます。

本番は一件ごとに `Pass::advance` を実行し、最後に `Pass::finish` で既存の打ち切り件数を加えます。任意長の分割証明が同じ遷移を実行します。戻り値と入力の対応を保証する前提は [TCB-27](../proofs/tcb-axioms.md) に記録しています。

## 5. ミューテーション非空虚一覧 / Mutation non-vacuity

50 体すべてが検証エラーで落ちます（`pdd-check.py --verify --mutations`）。M1-1〜M1-11 は実装の一か所を壊すもの、12〜32 はその追加、33〜50 は仕様・公開契約・補題の前提や計数の境界を壊して「定理が定義を縛っているか」を試すものです。

| ミュータント ID | 壊す箇所 | 落ちる不変条件（落ちる場所） |
| --- | --- | --- |
| `select-m1-01-anchored-overlap-strict` | `Anchored` の重なり判定を両端とも狭義に | C1（`classify_alignment`） |
| `select-m1-02-half-width-ignored` | `half_width_ns` を無視 | C1 |
| `select-m1-03-bounded-and-to-or` | `Bounded` の包含を `&&` から `\|\|` に | C1・C4 |
| `select-m1-04-centre-override-strict` | 中心判定の上端を狭義に（トリガー時刻ちょうどが落ちる） | C2（`classify_record`） |
| `select-m1-05-frame-out-exclusive` | OUT フレームを含めない | C2 |
| `select-m1-06-main-before-prior` | `main` を既存サイドカーより先に処理 | P3・P5（`partition`） |
| `select-m1-07-excluded-not-counted` | 除外件数を数えない | P1・P4（ループ不変条件） |
| `select-m1-08-record-cap-off-by-one` | 件数上限を 1 つ緩める | P5（`fits`） |
| `select-m1-09-save-window-off-by-one` | `i64::MIN` での保持を 1 ns ずらす | W1 |
| `select-m1-10-closed-window-keeps-out` | OUT の `− 1` を落とす | T1 |
| `select-m1-11-drain-heartbeat-strict` | ハートビートの到達判定を狭義に | W3 |
| `select-m1-12-anchored-upper-bound-strict`、`-13-anchored-lower-bound-strict` | M1-1 を片側ずつ | C1 |
| `select-m1-14-bounded-touching-is-out` | 窓に接する `Bounded` を窓外に | C1・C4 |
| `select-m1-15-cross-boot-anchored-dropped`、`-16-cross-boot-frame-dropped` | 別 boot を窓外と確定 | C3 |
| `select-m1-17-centre-override-lower-strict`、`-18-frame-in-exclusive` | 窓の始端・IN フレームを含めない | C2 |
| `select-m1-19-proximity-late-margin-dropped`、`-20-proximity-ignored` | 受信近傍のマージン・近傍判定を無視 | P4 |
| `select-m1-21-prior-sidecar-classified` | 既存サイドカーを時刻で分類 | P3 |
| `select-m1-22-byte-cap-off-by-one`、`-23-quarantine-bytes-not-accumulated` | バイト上限をずらす・積算しない | P5 |
| `select-m1-24-prior-truncated-dropped` | 元バンドルの打ち切り件数を引き継がない | P1 |
| `select-m1-25-save-window-collapses-on-underflow` | 下限で窓を 1 点に潰す | W1 |
| `select-m1-26-stopped-anchor-after-host-time`、`-27-live-anchor-takes-earlier-time`、`-28-retained-age-not-held` | アンカーの選び方・経過時間の上限 | W2 |
| `select-m1-29-drain-timeout-strict` | タイムアウト判定を狭義に | W3 |
| `select-m1-30-closed-window-start-from-last-frame` | 始端を末尾フレームから測る | T1 |
| `select-m1-31-closed-window-empty-range-accepted`、`-32-closed-window-overflow-clamped` | 空区間を受け入れる・溢れを飽和させる | T2 |
| `select-m1-33-spec-interval-half-open` | 仕様の閉区間を左開に | C1（`lemma_meets_iff`・`lemma_within_iff`） |
| `select-m1-34-spec-containment-ignores-indices` | 窓の包含から番号の包含を外す | C5（`lemma_classify_record_monotone`） |
| `select-m1-35-spec-main-before-prior` | 仕様の処理順を逆に | P3（`lemma_prior_is_quarantined_or_truncated` ほか） |
| `select-m1-36-spec-record-cap-off-by-one` | 仕様の件数上限を緩める | P5（`lemma_kept_within_caps`・`lemma_greedy_cap_exact`） |
| `select-m1-37-retrim-without-covering-window` | P7 から窓の前提を外す | P7（`lemma_full_range_retrim_lossless`） |
| `select-m1-38-spec-closed-end-keeps-out` | 仕様から `− 1` を落とす | T1（`lemma_closed_window_keeps_duration`・具体例） |
| `select-m1-39-spec-drain-strict` | 仕様の到達判定を狭義に | W3（具体例） |
| `select-m1-40-frame-trim-without-time-containment`、`-41-frame-trim-without-index-bound` | 保存物のフレーム指定トリムの前提を 1 つずつ外す | P7（`lemma_frame_trim_of_save_keeps_confirmed`） |
| `select-m1-42-partition-contract`、`-43-save-start-contract`、`-44-anchor-contract`、`-45-closed-contract` | 公開関数の事後条件から判定列・保存始端・停止中のアンカー・非空トリム窓の保証を外す | 公開関数の戻り値を使う `lemma_partition_result`、`lemma_save_result`、`lemma_closed_window_result` |
| `select-m1-46-containment-vacuous`、`-47-swap-identity` | 窓の包含を常に偽にする、交換後の端点を同順にする | C5・C6 の `lemma_window_operations` |
| `select-m1-48-truncation-u16` | 打ち切りの累計を 65,536 件で 0 に戻す | P1 の `Pass::finish` |
| `select-m1-49-drain-contract`、`-50-empty-only` | ドレインの待機と打ち切りを区別しない、分割を空入力だけに限定する | W3 の `lemma_drain_result`、全入力の `lemma_kernel_accepts_all_inputs` |

## 6. レビューチェックリスト

- [ ] 2 節の自然文が、`select.rs` の `ensures`・`lemma_*` と同じ意味になっている
- [ ] 3 節の「変更あり」「微差あり」の 2 件を受け入れる
- [ ] 4 節の P7 の前提（本番では未保証）を受け入れる、または窓の作り方を別の変更で直す
- [ ] 全ミュータントが killed（`pdd-check.py --verify --mutations`）
- [ ] `verus!` の外に本番コードがない（`pdd-check.py --static-only`）
- [ ] K1・K2・K24 の Kani 検査が、同じカーネルを通ったまま通る（`core/scripts/pdd-kani.sh arb-core --harness k1_ --harness k2_ --harness k24_`）
