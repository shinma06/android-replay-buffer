# INTENT-006 MP4 tick からナノ秒への変換

対象は `core/crates/arb-verified/src/ticks.rs`（K9、SPEC-03）。

## 1. 目的

SPEC-03 の MP4 サンプル時刻と尺を同じ時刻単位で扱う。入力は全 i64 または u64 と、正の u32 timescale。

## 2. 不変条件

| ID | 契約 |
| --- | --- |
| K9-1 | 符号なしでは tick × 10⁹ / timescale の床を取り、u64 の最大値で飽和する。 |
| K9-2 | 符号付きでは絶対値を割り、元の符号を戻して i64 の上下限で飽和する。負の端数はゼロ方向に切り捨てる。 |
| K9-3 | 同じ timescale で、両変換とも入力に対して非減少。 |
| K9-4 | 中間積は符号付きの絶対値で 2⁹³ 未満、符号なしで 2⁹⁴ 未満。どちらも u128 に収まる。 |
| K9-5 | 0 は 0、timescale = 10⁹ は恒等変換。 |
| K9-6 | 非飽和で timescale が 1〜500,000,000 のとき、変換後の ns を timeline の最近接丸めで戻すと元の tick と一致。 |

K9-1・K9-2・K9-5 は `lemma_unsigned_result` と `lemma_signed_result`、K9-3 は両方の `*_order_result`、K9-4 は `lemma_product_bounds`、K9-6 は `lemma_round_trip_result` が扱う。

## 3. エッジケース

i64::MIN の絶対値も広い型で表す。timescale 800,000,000 の 3 tick は 3 ns に切り捨てられ、逆変換は 2 tick。timescale 0 は契約外で、本番と同じく整数除算でパニックする。

## 4. 信頼境界

TCB-31 に正の timescale を保証する全本番経路を列記する。RS-7 と timescale 1 の必須 Kani が mp4 側の両入口を検査する。Verus は同じソースから消去して実行する整数変換を検証し、MP4 の読み書きと外部の時計を対象外にする。

## 5. ミューテーション非空虚

10 件の実装変異は順序を変えた除算・単位・符号・端数・飽和先を試す。8 件の仕様変異は商の一方向だけの制約、負値の床、早すぎる飽和、事前条件の強化、逆変換の成立範囲の過大主張を試す。 各変異が壊す条件と観測する関数は [ticks.json](mutants/ticks.json) に記録する。

## 6. レビューで確認する証拠

- 公開関数の事前条件は `lemma_public_domain`、返り値は公開関数の `ensures` を前提とする定理で確認する。
- PDD レシートで静的違反 0、Verus エラー 0、全変異の検証エラーを確認する。
