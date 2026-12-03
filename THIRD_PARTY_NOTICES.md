# 第三者ソフトウェアの表示（Third-Party Notices）

Android Replay Buffer（ARB）本体は `MIT OR Apache-2.0` のデュアルライセンスです（[`LICENSE-MIT`](LICENSE-MIT) / [`LICENSE-APACHE`](LICENSE-APACHE)）。
このファイルは、配布物に同梱または静的リンクされる主な第三者ソフトウェアとそのライセンスを記録します。GPL / AGPL / LGPL を選択して利用している依存はありません。

## 同梱するバイナリ・コード

| 名称 | 版 | ライセンス | 用途 / 所在 |
| --- | --- | --- | --- |
| scrcpy-server（Genymobile / Romain Vimont） | v5.0.1 | Apache-2.0 | 端末側の画面・音声取得。未改変のバイナリを `third-party/scrcpy/scrcpy-server-v5.0.1` に置き、`device-agent/build.sh --with-scrcpy-audio` が `replay-scrcpy-audio.dex.jar` に取り込みます。ライセンス全文は [`third-party/scrcpy/LICENSE.txt`](third-party/scrcpy/LICENSE.txt)。 |
| 修正版 `AudioRecordReader.java` | scrcpy v5.0.1 由来 | Apache-2.0 | 音声バッファの PTS 計算の修正（[`third-party/scrcpy/AudioRecordReader.java`](third-party/scrcpy/AudioRecordReader.java)）。修正内容は [`device-agent/NOTICE.md`](device-agent/NOTICE.md)。 |
| OpenH264（Cisco）／ Rust クレート `openh264`・`openh264-sys2` | クレート 0.9.x | BSD-2-Clause | H.264 のデコードとエンコード（トリム・共有 MP4・タップ焼き込みの再エンコード）。ソースからビルドして静的リンクします。 |
| `h264-reader` | 0.9.x | MIT OR Apache-2.0 | フレームを復号せず、各 GOP の H.264 パラメータセットから映像寸法を取得。 |
| `rusty_aac` | 2.x | Apache-2.0 | AAC の処理（音声付き保存・書き出し）。 |
| SQLite（`rusqlite` / `libsqlite3-sys` の bundled ビルド） | rusqlite 0.35 | SQLite 本体はパブリックドメイン、`rusqlite` は MIT | 保存バンドル・カタログのメタデータ。 |
| Verus 標準ライブラリ `vstd` と `verus_builtin` / `verus_builtin_macros` / `verus_state_machines_macros` | 0.0.0-2026-11-29-0413（`verus_builtin*` は 0.0.0-2026-11-22-0344） | MIT | 検証済みの純粋カーネル `core/crates/arb-verified` の唯一の依存。`verus!` マクロの形式記述はコンパイル時に消去され、実行時の依存は増えない。著作権表示は下の「Verus の著作権表示」。 |
| `verus_syn` / `verus_prettyplease` / `convert_case` / `synstructure` 0.13 | 0.0.0-2026-11-01-0251 / 同 / 0.4.0 / 0.13.2 | `verus_syn`・`verus_prettyplease` は MIT OR Apache-2.0、`convert_case`・`synstructure` は MIT | 上記 `verus_builtin_macros` の推移的依存（コンパイル時のみ）。 |
| `serde_path_to_error` | 0.1.x | MIT OR Apache-2.0 | RPC 引数のデコードエラーにフィールド名を付与。 |
| regex-lite | 0.1.x | MIT OR Apache-2.0 | MCP 入力スキーマの文字列パターン検証。 |
| `png` | 0.17.x | MIT OR Apache-2.0 | フレーム PNG の符号化と、JPEG タイル作成時の PNG の読み込み。 |
| Gson | 2.14.0 | Apache-2.0 | IDE プラグイン（`client-core`）の JSON 処理。 |
| Error Prone Annotations（Gson の推移的依存） | 2.48.0 | Apache-2.0 | IDE プラグイン ZIP の `lib/` に同梱される注釈のみのライブラリ。 |

## 開発・検証専用の依存（配布物に含まれない）

次のツール・ライブラリはテストと検証にだけ使います。プラグイン ZIP・CLI バイナリには同梱もリンクもされません。

| 名称 | 版 | ライセンス | 用途 |
| --- | --- | --- | --- |
| Konsist（`com.lemonappdev:konsist`） | 0.17.3 | Apache-2.0 | `ide-plugin` の `testImplementation`。アーキテクチャ規則 KON-1..5。 |
| Stateright | 0.31 | MIT | `arbd` の `dev-dependencies`。状態モデル S1–S3。 |
| proptest / tempfile | 1.x / 3.x | MIT OR Apache-2.0 | Rust の `dev-dependencies`。プロパティテスト G1–G7。 |
| `jpeg-decoder` | 0.3.2 | MIT OR Apache-2.0 | `arb-media` の `dev-dependencies`。自前 JPEG エンコーダの出力を独立した実装で復号し、寸法と画質（PSNR）を確かめる。 |
| Kani / Miri | Kani 0.68.0 / nightly | MIT OR Apache-2.0 | CI ツール（`.github/workflows/pdd-kani.yml`）。依存としては組み込みません。 |
| Verus（検証器）と同梱の Z3 | release/0.2026.11.29.f823b28 / Z3 4.16.0 | どちらも MIT | CI と手元のツール（`.github/workflows/pdd-verus.yml`、`core/scripts/pdd-install-verus.sh`）。SHA-256 で固定した公式リリースを取得し、配布物には同梱しません。 |

`arb_inspect_frames` の JPEG タイル（#586-G）は `arb-media/src/jpeg.rs` の自前実装（本体と同じ `MIT OR Apache-2.0`）です。ITU-T T.81 の規格表（附属書 K の量子化表・ハフマン表）と浮動小数点の DCT だけで構成し、第三者のコードを含みません。候補だった `jpeg-encoder` クレートは 0.6 以降 `(MIT OR Apache-2.0) AND IJG` を宣言し、DCT 部分が IJG（libjpeg）由来であるため採用していません。

OpenH264 について: Cisco 配布のバイナリに付く特許ライセンス（AVC/H.264 特許プール費用の Cisco 負担）は、Cisco が配布したバイナリにのみ適用されます。ARB はソースからビルドして静的リンクするため、H.264 に関する特許上の扱いは利用者・配布者が各自確認してください。

## OpenH264 の再配布条件

```text
Copyright (c) 2013, Cisco Systems
All rights reserved.

Redistribution and use in source and binary forms, with or without modification,
are permitted provided that the following conditions are met:

* Redistributions of source code must retain the above copyright notice, this
  list of conditions and the following disclaimer.

* Redistributions in binary form must reproduce the above copyright notice, this
  list of conditions and the following disclaimer in the documentation and/or
  other materials provided with the distribution.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND
ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED
WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR
ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES
(INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES;
LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON
ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

## Verus の著作権表示

`vstd` と `verus_builtin*` は Verus プロジェクトの MIT ライセンスで配布されています。

```text
MIT License

Copyright (c) 2021 The Verus Contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Rust 依存クレート

`core/Cargo.lock` に固定した Rust 依存（ワークスペースの本体クレートを含む 371 パッケージ）は、いずれも MIT、Apache-2.0、BSD-2-Clause、BSD-3-Clause、Zlib、Unicode-3.0、Unlicense、0BSD などの許容ライセンスです。ライセンスは `cargo metadata` から取得し、`core/scripts/check-licenses.py`（`core/scripts/verify.sh` の第 4 ゲート、CI の `test` / `os-parity`）で SPDX 式を評価しています。

- 検査結果: `license-check: OK (371 packages checked, 0 GPL/AGPL violations)`
- 複数のライセンスを選べる依存は、許容ライセンスの選択肢で利用します。たとえば `r-efi 6.0.0` は `MIT OR Apache-2.0 OR LGPL-2.1-or-later` の式で、MIT を選択しています。LGPL の選択肢は使っていません。
- 検査は GPL / AGPL / LGPL をいずれも拒否し、許容ライセンスで満たせない依存があると失敗します。

各クレートのライセンス全文は、その crates.io 配布物に含まれます。依存の一覧は次で再生成できます。

```bash
cargo metadata --manifest-path core/Cargo.toml --format-version 1 --locked
python3 core/scripts/check-licenses.py --manifest-path core/Cargo.toml
```

## ビルド時のみ使う道具（配布しません）

- BeautifulRust（Morgan Linton、<https://github.com/morganlinton/BeautifulRust>、MIT）の厳格 lint 設定。`core/Cargo.toml` の `[workspace.lints]` と `core/clippy.toml` に取り込み、`cargo clippy -D warnings` の検査にだけ使います。著作権表示は下の「BeautifulRust の著作権表示」。
- Android SDK の `android.jar`（プラットフォームスタブ、Apache-2.0）と Build-Tools `d8`。端末側 DEX のビルドにだけ使います。
- JetBrains IntelliJ Platform / Android Studio / Jewel / Compose。IDE プラグインは実行時に IDE 側が提供するものを利用し、配布物には含めません。

## BeautifulRust の著作権表示

```text
MIT License

Copyright (c) 2026 Morgan Linton

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## 連絡先

ライセンスや帰属表示に関する指摘は <https://github.com/shinma06/android-replay-buffer/issues> へお願いします。
