# INTENT-<kernel>: <カーネル名 / Kernel name>

> 人が読んで確かめるための意図書です。証明の中身ではなく「何を守りたいか」を書きます。`INTENT-<kernel>.md` として写し、PR のレシートに載せます。
> A human-reviewable record of what the kernel must guarantee, not how it is proved. Copy to `INTENT-<kernel>.md`.

- 対象 / Target: `core/crates/arb-verified/src/<kernel>.rs`
- 関連する要求 / Related requirements: REQ-XX, SPEC-XX
- 作成者・レビュー者 / Author · Reviewer: …

## 1. 目的 / Purpose

<このカーネルがないと何が壊れるか。1〜3 文で。>

## 2. 不変条件 / Invariants

| ID | 不変条件（自然文） | Verus での表現（`ensures` / `invariant` / `lemma_*`） | 範囲（全 `u64` か、任意長か） |
| --- | --- | --- | --- |
| I-1 | | | |

## 3. エッジケースの判断 / Edge-case decisions

| 入力・状態 | 判断 | 理由（本番の挙動との差があれば明記） |
| --- | --- | --- |
| | | |

## 4. 信頼境界 / Trusted boundary

- このカーネルが証明に含めない部分（IO、時計、浮動小数点、呼び出し側が守る前提）:
- `requires` が呼び出し側に課す前提と、呼び出し側がそれを満たす根拠:
- `docs/proofs/tcb-axioms.md` に追記が必要か: はい / いいえ

## 5. ミューテーション非空虚一覧 / Mutation non-vacuity

`docs/pdd/mutants/<kernel>.json` の各ミュータントが、どの不変条件を試すか。

| ミュータント ID | 壊す箇所 | 落ちるべき不変条件 |
| --- | --- | --- |
| | | I-1 |

## 6. レビューチェックリスト

- [ ] 不変条件が自然文と `ensures` で同じ意味になっている
- [ ] `requires` が必要最小限で、呼び出し側に過剰な義務を課していない
- [ ] 全ミュータントが killed（`pdd-check.py --verify --mutations`）
- [ ] `verus!` の外に本番コードがない（`pdd-check.py --static-only`）
