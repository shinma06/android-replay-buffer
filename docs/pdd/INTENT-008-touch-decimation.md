# INTENT-008: タッチ軌跡の間引き（等間隔の添字選択）

- 対象 / Target: `core/crates/arb-verified/src/stride.rs`
- 本番の呼び出し元: `core/crates/arb-core/src/gesture.rs`（`decimate`。`classify_stroke` が Swipe の軌跡を最大 24 点に間引く）
- 関連する要求 / Related requirements: REQ-12、[SPEC-07「タップ・スワイプ・焼き込み」](../specs/SPEC-07-device-capture-audio-input.md)
- ミュータント: [`mutants/stride.json`](mutants/stride.json)（15 体。実装 8、仕様 4、公開契約 3）

## 1. 目的 / Purpose

Swipe の軌跡は、指を置いた点と離した点を必ず残したまま、最大 `cap` 点に間引いて保存します。どの標本を残すかは添字の整数計算だけで決まります。この計算を 1 つの純粋な関数 `decimate_indices(len, cap)` にし、全ての `usize` の `len`・`cap` について証明します。本番の `decimate` は返った添字で標本を取り出すだけで、歩幅の算術を持ちません。

これがないと、終点が欠ける、同じ標本を 2 回残す、順序が入れ替わる、長い軌跡で積が溢れる、といった不具合が、小さな件数の検査をすり抜けます。Kani の K7 は `len ≤ 5`・`cap ≤ 4` で同じ入口を別のソルバーで照合します（X1）。

## 2. 不変条件 / Invariants

間引きが働くのは `len > cap ≥ 2` のときです。それ以外（標本が上限以下、または上限が両端を保持できない 0・1）は全ての標本を残します。

| ID | 不変条件（自然文） | Verus での表現 | 範囲 |
| --- | --- | --- | --- |
| S-1 | 長さは厳密。`len > cap ≥ 2` なら `cap`、それ以外は `len`。したがって `cap ≥ 2` なら `min(len, cap)` | `lemma_decimate_result` の先頭 2 行 | 全 `usize` × `usize` |
| S-2 | 添字は全て `len` 未満で、狭義単調増加。同じ標本を 2 回残さず、順序を入れ替えない | `lemma_decimate_result` の `forall` 2 行、`lemma_stride_step`、`lemma_stride_increasing` | 全 `usize` × `usize` |
| S-3 | 端点を保持する。`len > cap ≥ 2` なら最初の添字は `0`、最後の添字は `len − 1` | `lemma_decimate_result` の `out@[0] == 0`、`out@[cap - 1] == len - 1` | 全 `usize` × `usize` |
| S-4 | 厳密な式。`len > cap ≥ 2` なら `i` 番目の添字は `floor(i × (len − 1) / (cap − 1))`（数学的整数での値）。積は `u128` に収まり、商は `len − 1` 以下 | `decimate_indices` の `ensures out@ == kept_indices(len, cap)`、`lemma_decimate_result` の式の行、`lemma_stride_fits`、`stride_index` の `ensures` | 全 `usize` × `usize` |
| S-5 | 素通し。`len ≤ cap` または `cap ≤ 1` なら添字は `0, 1, …, len − 1` | `lemma_decimate_result` の最後の行 | 全 `usize` × `usize` |
| S-6 | 全域。どの `len`・`cap` でも止まらず、0 で割らない | `decimate_indices` に `requires` がないこと、`lemma_kernel_accepts_all_inputs` | 全 `usize` × `usize` |

具体値での確認は `example_decimation` にあります（5 点を 3 点に: `[0, 2, 4]`、本番の上限で 200 点を 24 点に: 先頭 `0`・2 番目 `8`・最後 `199`、ちょうど収まる場合、上限 0 と 1、空の軌跡）。

## 3. エッジケースの判断 / Edge-case decisions

| 入力・状態 | 判断 | 理由（本番の挙動との差） |
| --- | --- | --- |
| `cap = 0`、`cap = 1` | 全ての標本を残す | 従来どおり。両端を保持できない上限では間引かない。本番の上限は定数 24 |
| `len = 0` | 空の列 | 従来どおり |
| `len = cap` | 全ての標本を残す | 従来どおり。歩幅の除算は行わない |
| `len = cap + 1` かつ `cap ≥ 2` | `cap` 点。歩幅は 1 より少し大きく、途中の 1 点だけを落とす | S-2 により重複しない |
| 積 `i × (len − 1)` が `usize` を超える | `u128` で厳密に計算する | 従来どおり。`usize` は 64 ビット以下なので積は `u128` に収まる（`lemma_stride_fits`） |
| 商が `usize` に収まらない | 起きない。商は `len − 1` 以下 | 従来は `usize::try_from(..).unwrap_or(len − 1)` で備えていた。到達しない分岐だったため、移管時に除いた。挙動の差なし |
| 添字列の確保 | 間引くときは `cap` 個、素通しなら `len` 個の添字を一時的に保持し、標本を写す | 従来は出力の標本列だけを組み立てていた。保持する標本と順序は同じ。1 ストロークにつき 1 回の処理で、標本数は 1 本の指の移動分 |

## 4. 信頼境界 / Trusted boundary

このカーネルが証明に含めない部分は次のとおりです。

- **標本の取り出し**。`decimate` は `decimate_indices(samples.len(), cap)` の各添字で `samples[index]` を写します。渡す長さが列の長さであること、添字の順に写すことは呼び出し側です。添字が範囲内であることは S-2 が保証します。Kani の K7（長さ・端点・無改変・厳密増加）と `gesture` の単体テストが実ラッパ経由で照合します。
- **座標と分類**。`f64` の座標、移動量による Tap／Swipe の判定（`f64::hypot`）、画面から映像への写像（K6、[TCB-29](../proofs/tcb-axioms.md)）は対象外です。
- **メモリ確保**。`Vec` の `push` の失敗。

`decimate_indices` に `requires` はありません。`docs/proofs/tcb-axioms.md` への公理の追加はありません（§2.5 のカーネル表と K7 の行を更新）。

`gesture.rs` がカーネルを呼び、括弧・型変換・整数メソッドを使った歩幅の式を手書きで持たないことは、`check-architecture.py` の RS-7 が見張ります。

## 5. ミューテーション非空虚一覧 / Mutation non-vacuity

15 体すべてが検証エラーで落ちます（`pdd-check.py --verify --mutations`）。資源上限（rlimit）だけで落ちるものはありません。

| ミュータント ID | 壊す箇所 | 落ちる不変条件（落ちる場所） |
| --- | --- | --- |
| `stride-e01-divides-by-cap` | 除数を `cap − 1` から `cap` に | S-3・S-4（`stride_index`） |
| `stride-e02-multiplies-in-usize` | 積を `usize` のまま計算 | S-4（`stride_index` の算術オーバーフロー検査） |
| `stride-e03-cap-one-enters-stride`、`stride-e04-cap-guard-dropped` | 上限 1（と 0）を間引きに回す | S-5・S-6（`decimate_indices`） |
| `stride-e05-stride-loop-stops-early` | 最後の 1 点を出力しない | S-1・S-3 |
| `stride-e06-identity-reversed`、`stride-e08-stride-reversed` | 添字を逆順に並べる | S-2・S-5 |
| `stride-e07-last-is-length` | 最後の添字を `len` に | S-2・S-3 |
| `stride-s01-stride-spec-divides-by-cap` | 仕様の除数を `cap` に | S-4（`lemma_decimate_result`） |
| `stride-s02-decimates-spec-cap-one` | 仕様が上限 1 を間引きの対象に | S-5（`example_decimation`） |
| `stride-s03-kept-spec-length-is-len`、`stride-s04-identity-spec-shifted` | 仕様の長さ・素通しの添字を変える | S-1・S-5（`lemma_decimate_result`） |
| `stride-p01-endpoints-with-cap-one` | 上限 1 でも両端を保持すると主張 | S-3（`lemma_decimate_result`） |
| `stride-p02-length-is-min-for-any-cap` | どの上限でも長さは `min(len, cap)` と主張 | S-1（`lemma_decimate_result`） |
| `stride-p03-step-without-room` | 狭義単調の補題から `len > cap` の前提を外す | S-2（`lemma_stride_step`） |

## 6. レビューチェックリスト

- [ ] 2 節の自然文が、`stride.rs` の `ensures`・`lemma_*` と同じ意味になっている
- [ ] 3 節の添字列の一時確保を受け入れる
- [ ] 全ミュータントが killed（`pdd-check.py --verify --mutations`）
- [ ] `verus!` の外に本番コードがない（`pdd-check.py --static-only`）
- [ ] `gesture.rs` がカーネルを呼び、歩幅の式を持たない（`check-architecture.py` の RS-7）
- [ ] K7 の必須 Kani 17 本が、同じカーネルを通ったまま通る（`core/scripts/pdd-kani.sh arb-core --harness k7_`）
