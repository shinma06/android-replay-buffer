# PDD Kit（Verus 版）

純粋なカーネルを [Verus](https://github.com/verus-lang/verus) で証明し、証明が空虚でないこと・抜け道がないことを機械で確かめる手順書です。ARB では `core/crates/arb-verified` が対象です。このディレクトリ以外に ARB 固有の前提はなく、他の Rust プロジェクトへそのまま持ち出せます（最後の節）。

## 5 段階の流れ

| 段階 | 何をするか | 成果物 |
| --- | --- | --- |
| `pdd-plan` | 証明したい性質を決める。純粋関数として切り出せるか（IO・時計・浮動小数点がない）を確かめる | [`INTENT-TEMPLATE.md`](INTENT-TEMPLATE.md) を写した `INTENT-<kernel>.md` の目的・不変条件 |
| `pdd-spec` | `verus!` の中に `spec fn` と `requires` / `ensures` を書く。エッジケースの判断を意図書に残す | `core/crates/arb-verified/src/<kernel>.rs` の仕様 |
| `pdd-prove` | 本体・ループ不変条件・補題を書き、検証が通るまで繰り返す | 同じファイルの `exec fn` / `proof fn` |
| `pdd-audit` | 反則封鎖とミューテーション非空虚を通す。仕様が緩ければミュータントが生き残るので、仕様を強める | `docs/pdd/mutants/<kernel>.json` |
| `pdd-ship` | PR を作る。CI が PDD レシートを要約に出す。信頼境界に変更があれば `docs/proofs/tcb-axioms.md` を更新する | PR とレシート |

## 手元のコマンド

`core/scripts/pdd-check.py` と `core/scripts/pdd-install-verus.sh` は `pdd-kit v1.0.0`（`216c2d4`）と同等です。

```bash
# 検証器を固定版で入れる（SHA-256 検証つき。出力の最終行が verus のパス）。
export PDD_VERUS_BIN="$(core/scripts/pdd-install-verus.sh)"   # 既にあるなら PDD_VERUS_BIN / ARB_VERUS_BIN を直接指定してもよい

python3 core/scripts/pdd-check.py --self-test                 # 反則封鎖と判定規則の自己試験（67 件・Verus 不要）
python3 core/scripts/pdd-check.py --static-only               # 版の一致 + 反則封鎖（Verus 不要。verify.sh が毎回実行）
python3 core/scripts/pdd-check.py --verify                    # + Verus で全検証（--no-cheating）
python3 core/scripts/pdd-check.py --seeds 1..10 --rlimit 2    # Z3 シード安定性（指定シード範囲を資源上限付きで全検証）
python3 core/scripts/pdd-check.py --verify --mutations --receipt pdd-receipt.md   # + ミューテーション非空虚 + レシート
python3 core/scripts/pdd-check.py --verify --mutations --lane 1 --lanes 8 --receipt pdd-receipt-lane-1.md   # 8 レーン分割実行（--mutation-shard 1/8 と同義）
python3 core/scripts/pdd-check.py --verify --mutations --verify-mode full          # 毎回新規ツリーで独立検証（既定は fast）
python3 core/scripts/pdd-check.py --sweep --module smoke      # 演算子ミューテーション探索（spec/exec 領域）
cargo test -p arb-verified --locked                           # Verus なしの通常ビルドとテスト
```

`pdd-install-verus.sh` は既定の rustup ツールチェーンを変えません。固定した `1.100.0-<target>` を最小プロファイルで追加するだけです。`--seeds` は Z3 の乱数シードを振って証明の揺らぎを検査し、`--sweep` は既存ミュータント一覧にない演算子変異を自動探索します。`--lane INDEX --lanes TOTAL`（`--mutation-shard INDEX/TOTAL`）は検証済みミュータント一覧を互いに素なレーンへ均等分割します（CI の `.github/workflows/pdd-verus.yml` は 8 レーン並列実行後に `verus (arb-verified)` で全レーンの網羅と重複 0・欠落 0 を検証します）。

## 版の固定

`core/scripts/verus-toolchain.json` が唯一の正本です（Verus のリリース・SHA-256・`vstd`・rustc）。`core/crates/arb-verified/Cargo.toml` の `vstd = "=…"` と `Cargo.lock` が一致しないと `pdd-check.py` が失敗します。更新するときは JSON、`Cargo.toml`、`Cargo.lock` を同じ PR で変えます。

## 反則封鎖

`verus --no-cheating` は `admit` / `assume` / `external_body` / `assume_specification` などを止めますが、次は止めません。`pdd-check.py` がコメントと文字列を除いたトークン列（`r#` 生識別子も正規化）で検査し、`verifier :: external` や `verifier::r#external` のような偽装も検出します。

| 抜け道 | 規則 |
| --- | --- |
| `#[verifier::external]`（検証を黙ってスキップ） | `AC-EXTERNAL` |
| `#[verifier::exec_allows_no_decreases_clause]`（停止しないループ）、`macro_rules!`（`verus!` の後に展開され未検証になる）、`axiom fn`、`#[verus::internal(...)]` | `AC-CHEAT` |
| `verus!` の外の `fn` / `impl` / `struct` / `enum` / `trait` / `const` / `static` / `type` / マクロ、`as verus` の別名（外側は `#![...]`、`mod`、`use`、モジュール直下の `#[cfg(test)] mod tests` だけ許す） | `AC-OUTSIDE` |
| `cfg(...)` / `cfg_attr(...)` / `cfg!(...)` による Cargo と Verus・ビルド構成の分岐（`verus_keep_ghost`、`verus_only`、`debug_assertions`、OS 分岐、`verus!` 内の `#[cfg(test)]` 等）。許すのは `use vstd::prelude::verus;` / `use vstd::prelude::*;` の 2 行、`#![cfg_attr(verus_keep_ghost, allow(missing_docs))]`、`#![cfg_attr(not(test), deny|forbid|warn(...))]` のみ | `AC-CFG` |
| `external_type_specification` / `external_trait_specification` / `external_trait_extension` / `inline_air_stmt` | `AC-CHEAT` |
| `unsafe`、`lib.rs` 先頭に `#![forbid(unsafe_code)]` がない | `AC-UNSAFE` |
| `admit` / `assume` / `assume_specification` / `external_body` / `external_fn_specification` / `verifier_skip`（深層防御） | `AC-CHEAT` |
| `#[path = …]`（`cfg_attr` 経由を含む）、`include!` / `use ...::include`、`build.rs`（走査外のコードを取り込める） | `AC-PATH` |

さらに `--verify` は検証済み件数が `docs/pdd/pdd-kit.json` の `min_verified` 以上であることを求めます。`external` で関数が黙って消えると件数が減るので、二重の備えになります。

## ミューテーション非空虚

証明が通っても、仕様が弱ければ本体を壊しても通ります。`docs/pdd/mutants/*.json` に「本体の一か所を壊す」宣言的なミュータントを書き、`--mutations` が全てを分離した一時ディレクトリで Verus にかけます。

```json
{ "id": "…", "file": "smoke.rs", "find": "壊す前の文字列", "replace": "壊した後の文字列", "why": "何を確かめるか", "witness": "落ちるべき関数名" }
```

- `find` はファイル内でちょうど 1 か所に一致しなければなりません。0 か所（陳腐化）も 2 か所以上（曖昧）も失敗します。
- 検証エラーで落ちれば killed。通ってしまえば survived で失敗です。
- 構文・名前解決・型のエラーで止まったものは invalid で失敗です（仕様ではなく打ち間違いを試したことになるため）。
- ソルバーが資源上限（rlimit）に達しただけのものは error で失敗です。証明が壊れたのか、探索が終わらなかったのかを区別できないためです。
- 全ミュータントを並列に実行します。必要な kill 率は 100% です。

### 判定する範囲と実行モード

`pdd-kit v1.0.0` では、ベースライン・全シード・全ミュータントのすべてで crate 全体に対して `--no-cheating` を維持し、検証エラーが出たミュータントは固定版 `rustc` による消去後コードのコンパイル確認も通します。

| `witness` | 判定の仕組み | 検証が通った場合 |
| --- | --- | --- |
| あり（推奨） | crate 全体を `--no-cheating --time-expanded` で検証し、関数別の検証結果から `witness` の失敗を厳密に帰属させる | survived。「この関数が落ちる」という記録が外れたことになるので、witness を直すか、仕様を強めます |
| なし | crate 全体を `--no-cheating` で検証し、crate 内のいずれかの検証エラーで killed とする | survived |

- `witness` は `file` の中でちょうど 1 回定義された関数名です。名前を変えると静的検査（`--self-test`）が失敗します。
- 仕様・契約を弱めるミュータントでは、呼び出し側から見た定理（`lemma_*_result`、`example_*` など）を `witness` にします。どの定理が意図を固定しているかが、ミュータントの一覧から読めます。
- 資源上限（rlimit）が曖昧なミュータントは `-V spinoff-all`（関数ごとに独立したソルバコンテキスト）で 1 回だけ再試行します。それでも rlimit のみなら error として失敗します。
- `--verify-mode fast`（既定）はワーカーごとに独立した一時ツリーを再利用して復元し、`--verify-mode full` はミュータントごとに新規ツリーを作り直します（どちらも `--no-cheating` の全 crate 検証を維持します）。

## 他のプロジェクトへ持ち出す

1. `core/scripts/pdd-check.py`、`pdd-install-verus.sh`、`verus-toolchain.json`、`docs/pdd/pdd-kit.json` をコピーする。
2. `pdd-kit.json` の `crate_dir`、`lockfile`、`toolchain`、`mutants_dir`、`min_verified` などを書き換える。
3. カーネルのクレートに `vstd = "=<verus-toolchain.json の vstd_version>"` を唯一の依存として置き、`lib.rs` に `#![forbid(unsafe_code)]` を書く。ワークスペースの `[lints.rust] unexpected_cfgs` に `check-cfg = ['cfg(verus_keep_ghost)', 'cfg(verus_only)']` を足す。
4. `python3 pdd-check.py --self-test` を CI の最初に、`--static-only` を毎回の検査に、`--verify --mutations --receipt` を Verus を入れたジョブに置く（`.github/workflows/pdd-verus.yml` が見本）。

## 信頼境界

Verus・Z3・固定した rustc・`vstd` の公理は信頼しています。範囲と未検証の境界は [`docs/proofs/tcb-axioms.md`](../proofs/tcb-axioms.md) の TCB-25 にあります。
