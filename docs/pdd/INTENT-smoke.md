# INTENT-smoke: パイプライン煙テスト用カーネル

- 対象 / Target: `core/crates/arb-verified/src/smoke.rs`
- 関連する要求 / Related requirements: なし（ARB のドメイン論理は持たない）

## 1. 目的 / Purpose

Verus による検証、反則封鎖、ミューテーション非空虚、通常の `cargo test` が一本の線でつながっていることを確かめる。ドメインのカーネルは、このレールの上に別の変更で足す。

## 2. 不変条件 / Invariants

| ID | 不変条件（自然文） | Verus での表現 | 範囲 |
| --- | --- | --- | --- |
| I-1 | `midpoint(lo, hi)` は `lo..=hi` の中にあり、`lo + (hi - lo) / 2` に等しく、どの `u64` の組でも溢れない | `midpoint` の `ensures` | `lo <= hi` なる全 `u64` |
| I-2 | `triangular(n)` は数学的な三角数 `0 + 1 + … + n` に等しく、`u64` に収まる | `triangular` の `ensures` とループ不変条件 | 全 `u32` |
| I-3 | 三角数の閉じた式 `2 * T(n) == n * (n + 1)` | `lemma_triangular_closed_form` | 全自然数（上限なし） |

## 3. エッジケースの判断 / Edge-case decisions

| 入力・状態 | 判断 | 理由 |
| --- | --- | --- |
| `lo == hi` | その値を返す | `(hi - lo) / 2 == 0` |
| `lo == 0, hi == u64::MAX` | `u64::MAX / 2` | `lo + hi` を作らないので溢れない |
| `n == 0` | `0` | ループに入らない |

## 4. 信頼境界 / Trusted boundary

- 証明に含めない部分: なし（IO・時計・浮動小数点を持たない）。
- `requires`: `midpoint` は `lo <= hi` を呼び出し側に求める。
- `docs/proofs/tcb-axioms.md` の TCB-25 だけに依存する。追記は不要。

## 5. ミューテーション非空虚一覧 / Mutation non-vacuity

| ミュータント ID | 壊す箇所 | 落ちるべき不変条件 |
| --- | --- | --- |
| `smoke-midpoint-wrong-divisor` | 除数を 2 から 3 に | I-1 |
| `smoke-midpoint-upper-bound` | `hi` をそのまま返す | I-1 |
| `smoke-triangular-off-by-one` | 累積を 1 ずらす | I-2（ループ不変条件） |
| `smoke-triangular-closed-form-spec` | 仕様の漸化式を 1 ずらす | I-3 |
