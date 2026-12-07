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

## 依存関係の全一覧（自動生成）

次の表は `core/scripts/check-licenses.py --write-notices` が生成し、`check-licenses.py`（Cargo）と `./gradlew checkRuntimeLicenses`（IDE プラグインの実行時クラスパス）が過不足なく一致することを検査します。手で編集しないでください。埋め込み POM にライセンスの記載がない成果物（`kotlin-stdlib` など）だけは、確認したライセンスを表に記録します。

<!-- BEGIN GENERATED cargo-inventory (python3 core/scripts/check-licenses.py --write-notices; do not edit) -->
### Rust クレート（`core/Cargo.lock` のワークスペース外の全 362 件）

| クレート | 版 | ライセンス（SPDX） |
| --- | --- | --- |
| `adler2` | 2.0.1 | 0BSD OR MIT OR Apache-2.0 |
| `ahash` | 0.8.13 | MIT OR Apache-2.0 |
| `arc-swap` | 1.9.5 | MIT OR Apache-2.0 |
| `ascii` | 1.1.0 | Apache-2.0 OR MIT |
| `async-broadcast` | 0.7.2 | MIT OR Apache-2.0 |
| `async-channel` | 2.5.0 | Apache-2.0 OR MIT |
| `async-executor` | 1.14.1 | Apache-2.0 OR MIT |
| `async-io` | 2.6.0 | Apache-2.0 OR MIT |
| `async-lock` | 3.5.0 | Apache-2.0 OR MIT |
| `async-process` | 2.5.0 | Apache-2.0 OR MIT |
| `async-recursion` | 1.2.0 | MIT OR Apache-2.0 |
| `async-signal` | 0.2.14 | Apache-2.0 OR MIT |
| `async-task` | 4.7.1 | Apache-2.0 OR MIT |
| `async-trait` | 0.1.92 | MIT OR Apache-2.0 |
| `atk` | 0.18.2 | MIT |
| `atk-sys` | 0.18.2 | MIT |
| `atomic-waker` | 1.1.2 | Apache-2.0 OR MIT |
| `autocfg` | 1.5.1 | Apache-2.0 OR MIT |
| `bit-set` | 0.11.1 | Apache-2.0 OR MIT |
| `bit-vec` | 0.10.2 | Apache-2.0 OR MIT |
| `bitflags` | 1.3.2 | MIT/Apache-2.0 |
| `bitflags` | 2.13.2 | MIT OR Apache-2.0 |
| `bitstream-io` | 4.10.0 | MIT/Apache-2.0 |
| `block-buffer` | 0.10.4 | MIT OR Apache-2.0 |
| `block2` | 0.6.2 | MIT |
| `blocking` | 1.7.0 | Apache-2.0 OR MIT |
| `borsh` | 1.8.1 | MIT OR Apache-2.0 |
| `borsh-derive` | 1.8.1 | Apache-2.0 |
| `bumpalo` | 3.20.4 | MIT OR Apache-2.0 |
| `bytemuck` | 1.25.2 | Zlib OR Apache-2.0 OR MIT |
| `bytes` | 1.12.2 | MIT |
| `cairo-rs` | 0.18.5 | MIT |
| `cairo-sys-rs` | 0.18.2 | MIT |
| `cc` | 1.11.3 | MIT OR Apache-2.0 |
| `cesu8` | 1.1.0 | Apache-2.0/MIT |
| `cfg-expr` | 0.15.8 | MIT OR Apache-2.0 |
| `cfg-if` | 1.0.5 | MIT OR Apache-2.0 |
| `cfg_aliases` | 0.2.2 | MIT |
| `chacha20` | 0.10.2 | MIT OR Apache-2.0 |
| `choice` | 0.0.2 | MIT |
| `chunked_transfer` | 1.5.0 | MIT OR Apache-2.0 |
| `combine` | 4.6.9 | MIT |
| `concurrent-queue` | 2.5.0 | Apache-2.0 OR MIT |
| `convert_case` | 0.4.0 | MIT |
| `core-foundation` | 0.10.1 | MIT OR Apache-2.0 |
| `core-foundation-sys` | 0.8.7 | MIT OR Apache-2.0 |
| `core-graphics` | 0.25.0 | MIT OR Apache-2.0 |
| `core-graphics-types` | 0.2.0 | MIT OR Apache-2.0 |
| `core_detect` | 1.0.0 | MIT/Apache-2.0 |
| `cpufeatures` | 0.2.17 | MIT OR Apache-2.0 |
| `cpufeatures` | 0.3.1 | MIT OR Apache-2.0 |
| `crc32fast` | 1.5.5 | MIT OR Apache-2.0 |
| `crossbeam-channel` | 0.5.17 | MIT OR Apache-2.0 |
| `crossbeam-queue` | 0.3.14 | MIT OR Apache-2.0 |
| `crossbeam-utils` | 0.8.23 | MIT OR Apache-2.0 |
| `crypto-common` | 0.1.7 | MIT OR Apache-2.0 |
| `dashmap` | 6.2.1 | MIT |
| `dbus` | 0.9.12 | Apache-2.0/MIT |
| `digest` | 0.10.7 | MIT OR Apache-2.0 |
| `dispatch2` | 0.3.1 | Zlib OR Apache-2.0 OR MIT |
| `displaydoc` | 0.2.7 | MIT OR Apache-2.0 |
| `dlopen2` | 0.8.2 | MIT |
| `dlopen2_derive` | 0.4.3 | MIT |
| `dpi` | 0.1.2 | Apache-2.0 AND MIT |
| `endi` | 1.1.1 | MIT |
| `enumflags2` | 0.7.12 | MIT OR Apache-2.0 |
| `enumflags2_derive` | 0.7.12 | MIT OR Apache-2.0 |
| `equivalent` | 1.0.3 | Apache-2.0 OR MIT |
| `errno` | 0.3.15 | MIT OR Apache-2.0 |
| `event-listener` | 5.4.2 | Apache-2.0 OR MIT |
| `event-listener-strategy` | 0.5.4 | Apache-2.0 OR MIT |
| `fallible-iterator` | 0.3.0 | MIT/Apache-2.0 |
| `fallible-streaming-iterator` | 0.1.9 | MIT/Apache-2.0 |
| `fastrand` | 2.5.0 | Apache-2.0 OR MIT |
| `fdeflate` | 0.3.7 | MIT OR Apache-2.0 |
| `field-offset` | 0.3.6 | MIT OR Apache-2.0 |
| `find-msvc-tools` | 0.1.15 | MIT OR Apache-2.0 |
| `flate2` | 1.1.11 | MIT OR Apache-2.0 |
| `fnv` | 1.0.7 | Apache-2.0 / MIT |
| `foldhash` | 0.1.5 | Zlib |
| `foreign-types` | 0.5.0 | MIT/Apache-2.0 |
| `foreign-types-macros` | 0.2.4 | MIT/Apache-2.0 |
| `foreign-types-shared` | 0.3.1 | MIT/Apache-2.0 |
| `form_urlencoded` | 1.2.3 | MIT OR Apache-2.0 |
| `four-cc` | 0.4.0 | MIT/Apache-2.0 |
| `futures-channel` | 0.3.34 | MIT OR Apache-2.0 |
| `futures-core` | 0.3.34 | MIT OR Apache-2.0 |
| `futures-executor` | 0.3.34 | MIT OR Apache-2.0 |
| `futures-io` | 0.3.34 | MIT OR Apache-2.0 |
| `futures-lite` | 2.6.1 | Apache-2.0 OR MIT |
| `futures-macro` | 0.3.34 | MIT OR Apache-2.0 |
| `futures-task` | 0.3.34 | MIT OR Apache-2.0 |
| `futures-util` | 0.3.34 | MIT OR Apache-2.0 |
| `gdk` | 0.18.2 | MIT |
| `gdk-pixbuf` | 0.18.5 | MIT |
| `gdk-pixbuf-sys` | 0.18.0 | MIT |
| `gdk-sys` | 0.18.2 | MIT |
| `gdkwayland-sys` | 0.18.2 | MIT |
| `gdkx11-sys` | 0.18.2 | MIT |
| `generic-array` | 0.14.7 | MIT |
| `getrandom` | 0.3.4 | MIT OR Apache-2.0 |
| `getrandom` | 0.4.3 | MIT OR Apache-2.0 |
| `gio` | 0.18.4 | MIT |
| `gio-sys` | 0.18.1 | MIT |
| `glib` | 0.18.5 | MIT |
| `glib-macros` | 0.18.5 | MIT |
| `glib-sys` | 0.18.1 | MIT |
| `gobject-sys` | 0.18.0 | MIT |
| `gtk` | 0.18.2 | MIT |
| `gtk-sys` | 0.18.2 | MIT |
| `gtk3-macros` | 0.18.2 | MIT |
| `h264-reader` | 0.9.0 | MIT/Apache-2.0 |
| `hashbrown` | 0.14.5 | MIT OR Apache-2.0 |
| `hashbrown` | 0.15.5 | MIT OR Apache-2.0 |
| `hashbrown` | 0.17.2 | MIT OR Apache-2.0 |
| `hashlink` | 0.10.0 | MIT OR Apache-2.0 |
| `heck` | 0.4.1 | MIT OR Apache-2.0 |
| `heck` | 0.5.0 | MIT OR Apache-2.0 |
| `hermit-abi` | 0.5.3 | MIT OR Apache-2.0 |
| `hex` | 0.4.3 | MIT OR Apache-2.0 |
| `hex-slice` | 0.1.4 | MIT |
| `httpdate` | 1.0.3 | MIT OR Apache-2.0 |
| `icu_collections` | 2.4.0 | Unicode-3.0 |
| `icu_locale_core` | 2.4.0 | Unicode-3.0 |
| `icu_normalizer` | 2.4.0 | Unicode-3.0 |
| `icu_normalizer_data` | 2.4.0 | Unicode-3.0 |
| `icu_properties` | 2.4.0 | Unicode-3.0 |
| `icu_properties_data` | 2.4.0 | Unicode-3.0 |
| `icu_provider` | 2.4.0 | Unicode-3.0 |
| `id-set` | 0.2.2 | MIT/Apache-2.0 |
| `idna` | 1.1.0 | MIT OR Apache-2.0 |
| `idna_adapter` | 1.2.2 | Apache-2.0 OR MIT |
| `indexmap` | 2.14.2 | Apache-2.0 OR MIT |
| `itoa` | 1.0.19 | MIT OR Apache-2.0 |
| `jni` | 0.21.1 | MIT/Apache-2.0 |
| `jni-sys` | 0.3.1 | MIT OR Apache-2.0 |
| `jni-sys` | 0.4.1 | MIT OR Apache-2.0 |
| `jni-sys-macros` | 0.4.1 | MIT OR Apache-2.0 |
| `jobserver` | 0.1.35 | MIT OR Apache-2.0 |
| `jpeg-decoder` | 0.3.2 | MIT OR Apache-2.0 |
| `js-sys` | 0.3.107 | MIT OR Apache-2.0 |
| `keyboard-types` | 0.8.3 | MIT OR Apache-2.0 |
| `ksni` | 0.3.7 | Unlicense |
| `libc` | 0.2.191 | MIT OR Apache-2.0 |
| `libdbus-sys` | 0.2.7 | Apache-2.0/MIT |
| `libsqlite3-sys` | 0.33.0 | MIT |
| `linux-raw-sys` | 0.12.1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| `litemap` | 0.8.3 | Unicode-3.0 |
| `lock_api` | 0.4.14 | MIT OR Apache-2.0 |
| `log` | 0.4.35 | MIT OR Apache-2.0 |
| `memchr` | 2.8.3 | Unlicense OR MIT |
| `memmap2` | 0.9.12 | MIT OR Apache-2.0 |
| `memoffset` | 0.9.1 | MIT |
| `miniz_oxide` | 0.8.9 | MIT OR Zlib OR Apache-2.0 |
| `miniz_oxide` | 0.9.1 | MIT OR Zlib OR Apache-2.0 |
| `mp4ra-rust` | 0.6.0 | MIT/Apache-2.0 |
| `mpeg4-audio-const` | 0.3.0 | MIT/Apache-2.0 |
| `muda` | 0.21.2 | Apache-2.0 OR MIT |
| `nasm-rs` | 0.3.2 | MIT OR Apache-2.0 |
| `ndk` | 0.9.0 | MIT OR Apache-2.0 |
| `ndk-context` | 0.1.1 | MIT OR Apache-2.0 |
| `ndk-sys` | 0.6.0+11769913 | MIT OR Apache-2.0 |
| `no_std_io2` | 0.9.4 | Apache-2.0 OR MIT |
| `nohash-hasher` | 0.2.0 | Apache-2.0 OR MIT |
| `num-traits` | 0.2.19 | MIT OR Apache-2.0 |
| `num_enum` | 0.7.6 | BSD-3-Clause OR MIT OR Apache-2.0 |
| `num_enum_derive` | 0.7.6 | BSD-3-Clause OR MIT OR Apache-2.0 |
| `objc2` | 0.6.5 | MIT |
| `objc2-app-kit` | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| `objc2-cloud-kit` | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| `objc2-core-data` | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| `objc2-core-foundation` | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| `objc2-core-graphics` | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| `objc2-core-image` | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| `objc2-core-location` | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| `objc2-core-text` | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| `objc2-encode` | 4.1.0 | MIT |
| `objc2-foundation` | 0.3.2 | MIT |
| `objc2-io-surface` | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| `objc2-quartz-core` | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| `objc2-ui-kit` | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| `objc2-user-notifications` | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| `once_cell` | 1.21.4 | MIT OR Apache-2.0 |
| `openh264` | 0.9.10 | BSD-2-Clause |
| `openh264-sys2` | 0.9.10 | BSD-2-Clause |
| `ordered-stream` | 0.2.0 | MIT OR Apache-2.0 |
| `pango` | 0.18.3 | MIT |
| `pango-sys` | 0.18.0 | MIT |
| `parking` | 2.2.1 | Apache-2.0 OR MIT |
| `parking_lot` | 0.12.5 | MIT OR Apache-2.0 |
| `parking_lot_core` | 0.9.12 | MIT OR Apache-2.0 |
| `pastey` | 0.2.3 | MIT OR Apache-2.0 |
| `percent-encoding` | 2.3.2 | MIT OR Apache-2.0 |
| `pin-project-lite` | 0.2.18 | Apache-2.0 OR MIT |
| `piper` | 0.2.5 | MIT OR Apache-2.0 |
| `pkg-config` | 0.3.34 | MIT OR Apache-2.0 |
| `png` | 0.17.16 | MIT OR Apache-2.0 |
| `png` | 0.18.1 | MIT OR Apache-2.0 |
| `polling` | 3.11.0 | Apache-2.0 OR MIT |
| `potential_utf` | 0.1.6 | Unicode-3.0 |
| `ppv-lite86` | 0.2.21 | MIT OR Apache-2.0 |
| `proc-macro-crate` | 1.3.1 | MIT OR Apache-2.0 |
| `proc-macro-crate` | 2.0.2 | MIT OR Apache-2.0 |
| `proc-macro-crate` | 3.5.0 | MIT OR Apache-2.0 |
| `proc-macro-error` | 1.0.4 | MIT OR Apache-2.0 |
| `proc-macro-error-attr` | 1.0.4 | MIT OR Apache-2.0 |
| `proc-macro2` | 1.0.107 | MIT OR Apache-2.0 |
| `proptest` | 1.12.0 | MIT OR Apache-2.0 |
| `quick-error` | 1.2.3 | MIT/Apache-2.0 |
| `quote` | 1.0.47 | MIT OR Apache-2.0 |
| `r-efi` | 5.3.0 | MIT OR Apache-2.0 OR LGPL-2.1-or-later |
| `r-efi` | 6.0.0 | MIT OR Apache-2.0 OR LGPL-2.1-or-later |
| `rand` | 0.10.4 | MIT OR Apache-2.0 |
| `rand` | 0.9.5 | MIT OR Apache-2.0 |
| `rand_chacha` | 0.9.0 | MIT OR Apache-2.0 |
| `rand_core` | 0.10.1 | MIT OR Apache-2.0 |
| `rand_core` | 0.9.5 | MIT OR Apache-2.0 |
| `rand_xorshift` | 0.5.0 | MIT OR Apache-2.0 |
| `raw-window-handle` | 0.6.2 | MIT OR Apache-2.0 OR Zlib |
| `redox_syscall` | 0.5.18 | MIT |
| `regex-lite` | 0.1.9 | MIT OR Apache-2.0 |
| `regex-syntax` | 0.8.12 | MIT OR Apache-2.0 |
| `rfc6381-codec` | 0.3.0 | MIT/Apache-2.0 |
| `rusqlite` | 0.35.0 | MIT |
| `rustc_version` | 0.4.1 | MIT OR Apache-2.0 |
| `rustix` | 1.1.6 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| `rustversion` | 1.0.23 | MIT OR Apache-2.0 |
| `rusty-fork` | 0.3.1 | MIT/Apache-2.0 |
| `rusty_aac` | 2.1.5 | Apache-2.0 |
| `safe_arch` | 1.2.0 | Zlib OR Apache-2.0 OR MIT |
| `same-file` | 1.0.6 | Unlicense/MIT |
| `scopeguard` | 1.2.0 | MIT OR Apache-2.0 |
| `semver` | 1.0.28 | MIT OR Apache-2.0 |
| `serde` | 1.0.229 | MIT OR Apache-2.0 |
| `serde_core` | 1.0.229 | MIT OR Apache-2.0 |
| `serde_derive` | 1.0.229 | MIT OR Apache-2.0 |
| `serde_json` | 1.0.154 | MIT OR Apache-2.0 |
| `serde_path_to_error` | 0.1.20 | MIT OR Apache-2.0 |
| `serde_repr` | 0.1.21 | MIT OR Apache-2.0 |
| `serde_spanned` | 0.6.9 | MIT OR Apache-2.0 |
| `sha2` | 0.10.9 | MIT OR Apache-2.0 |
| `shlex` | 2.0.1 | MIT OR Apache-2.0 |
| `signal-hook-registry` | 1.4.8 | MIT OR Apache-2.0 |
| `simd-adler32` | 0.3.10 | MIT |
| `slab` | 0.4.12 | MIT |
| `smallvec` | 1.16.6 | MIT OR Apache-2.0 |
| `stable_deref_trait` | 1.2.1 | MIT OR Apache-2.0 |
| `stateright` | 0.31.0 | MIT |
| `syn` | 1.0.109 | MIT OR Apache-2.0 |
| `syn` | 2.0.119 | MIT OR Apache-2.0 |
| `syn` | 3.0.10 | MIT OR Apache-2.0 |
| `synstructure` | 0.13.2 | MIT |
| `synstructure` | 0.14.0 | MIT |
| `system-deps` | 6.2.2 | MIT OR Apache-2.0 |
| `tao` | 0.37.3 | Apache-2.0 |
| `tao-macros` | 0.1.4 | MIT OR Apache-2.0 |
| `target-lexicon` | 0.12.16 | Apache-2.0 WITH LLVM-exception |
| `task-local` | 0.1.1 | MIT OR Apache-2.0 |
| `tempfile` | 3.27.0 | MIT OR Apache-2.0 |
| `thiserror` | 1.0.69 | MIT OR Apache-2.0 |
| `thiserror` | 2.0.21 | MIT OR Apache-2.0 |
| `thiserror-impl` | 1.0.69 | MIT OR Apache-2.0 |
| `thiserror-impl` | 2.0.21 | MIT OR Apache-2.0 |
| `tiny_http` | 0.12.0 | MIT OR Apache-2.0 |
| `tinystr` | 0.8.5 | Unicode-3.0 |
| `toml` | 0.8.2 | MIT OR Apache-2.0 |
| `toml_datetime` | 0.6.3 | MIT OR Apache-2.0 |
| `toml_datetime` | 1.1.3+spec-1.1.0 | MIT OR Apache-2.0 |
| `toml_edit` | 0.19.15 | MIT OR Apache-2.0 |
| `toml_edit` | 0.20.2 | MIT OR Apache-2.0 |
| `toml_edit` | 0.25.20+spec-1.1.0 | MIT OR Apache-2.0 |
| `toml_parser` | 1.1.6+spec-1.1.0 | MIT OR Apache-2.0 |
| `tracing` | 0.1.44 | MIT |
| `tracing-attributes` | 0.1.31 | MIT |
| `tracing-core` | 0.1.36 | MIT |
| `tray-icon` | 0.26.1 | MIT OR Apache-2.0 |
| `typenum` | 1.20.1 | MIT OR Apache-2.0 |
| `uds_windows` | 1.2.1 | MIT |
| `unarray` | 0.1.4 | MIT OR Apache-2.0 |
| `unicode-ident` | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 |
| `unicode-segmentation` | 1.13.3 | MIT OR Apache-2.0 |
| `url` | 2.5.9 | MIT OR Apache-2.0 |
| `utf8_iter` | 1.1.0 | Apache-2.0 OR MIT |
| `utf_types` | 1.0.0 | Apache-2.0 OR MIT |
| `uuid` | 1.29.3 | Apache-2.0 OR MIT |
| `vcpkg` | 0.2.15 | MIT/Apache-2.0 |
| `version-compare` | 0.2.1 | MIT |
| `version_check` | 0.9.5 | MIT/Apache-2.0 |
| `verus_builtin` | 0.0.0-2026-11-22-0344 | MIT |
| `verus_builtin_macros` | 0.0.0-2026-11-22-0344 | MIT |
| `verus_prettyplease` | 0.0.0-2026-11-01-0251 | MIT OR Apache-2.0 |
| `verus_state_machines_macros` | 0.0.0-2026-11-29-0413 | MIT |
| `verus_syn` | 0.0.0-2026-11-01-0251 | MIT OR Apache-2.0 |
| `vstd` | 0.0.0-2026-11-29-0413 | MIT |
| `wait-timeout` | 0.2.1 | MIT/Apache-2.0 |
| `walkdir` | 2.5.1 | Unlicense/MIT |
| `wasip2` | 1.0.4+wasi-0.2.12 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| `wasm-bindgen` | 0.2.130 | MIT OR Apache-2.0 |
| `wasm-bindgen-macro` | 0.2.130 | MIT OR Apache-2.0 |
| `wasm-bindgen-macro-support` | 0.2.130 | MIT OR Apache-2.0 |
| `wasm-bindgen-shared` | 0.2.130 | MIT OR Apache-2.0 |
| `wide` | 1.7.1 | Zlib OR Apache-2.0 OR MIT |
| `winapi` | 0.3.9 | MIT/Apache-2.0 |
| `winapi-i686-pc-windows-gnu` | 0.4.0 | MIT/Apache-2.0 |
| `winapi-util` | 0.1.11 | Unlicense OR MIT |
| `winapi-x86_64-pc-windows-gnu` | 0.4.0 | MIT/Apache-2.0 |
| `windows` | 0.62.2 | MIT OR Apache-2.0 |
| `windows-collections` | 0.3.2 | MIT OR Apache-2.0 |
| `windows-core` | 0.62.2 | MIT OR Apache-2.0 |
| `windows-future` | 0.3.2 | MIT OR Apache-2.0 |
| `windows-implement` | 0.60.2 | MIT OR Apache-2.0 |
| `windows-interface` | 0.59.3 | MIT OR Apache-2.0 |
| `windows-link` | 0.2.1 | MIT OR Apache-2.0 |
| `windows-numerics` | 0.3.1 | MIT OR Apache-2.0 |
| `windows-result` | 0.4.1 | MIT OR Apache-2.0 |
| `windows-strings` | 0.5.1 | MIT OR Apache-2.0 |
| `windows-sys` | 0.45.0 | MIT OR Apache-2.0 |
| `windows-sys` | 0.59.0 | MIT OR Apache-2.0 |
| `windows-sys` | 0.61.2 | MIT OR Apache-2.0 |
| `windows-targets` | 0.42.2 | MIT OR Apache-2.0 |
| `windows-targets` | 0.52.6 | MIT OR Apache-2.0 |
| `windows-threading` | 0.2.1 | MIT OR Apache-2.0 |
| `windows-version` | 0.1.7 | MIT OR Apache-2.0 |
| `windows_aarch64_gnullvm` | 0.42.2 | MIT OR Apache-2.0 |
| `windows_aarch64_gnullvm` | 0.52.6 | MIT OR Apache-2.0 |
| `windows_aarch64_msvc` | 0.42.2 | MIT OR Apache-2.0 |
| `windows_aarch64_msvc` | 0.52.6 | MIT OR Apache-2.0 |
| `windows_i686_gnu` | 0.42.2 | MIT OR Apache-2.0 |
| `windows_i686_gnu` | 0.52.6 | MIT OR Apache-2.0 |
| `windows_i686_gnullvm` | 0.52.6 | MIT OR Apache-2.0 |
| `windows_i686_msvc` | 0.42.2 | MIT OR Apache-2.0 |
| `windows_i686_msvc` | 0.52.6 | MIT OR Apache-2.0 |
| `windows_x86_64_gnu` | 0.42.2 | MIT OR Apache-2.0 |
| `windows_x86_64_gnu` | 0.52.6 | MIT OR Apache-2.0 |
| `windows_x86_64_gnullvm` | 0.42.2 | MIT OR Apache-2.0 |
| `windows_x86_64_gnullvm` | 0.52.6 | MIT OR Apache-2.0 |
| `windows_x86_64_msvc` | 0.42.2 | MIT OR Apache-2.0 |
| `windows_x86_64_msvc` | 0.52.6 | MIT OR Apache-2.0 |
| `winnow` | 0.5.40 | MIT |
| `winnow` | 1.0.5 | MIT |
| `wit-bindgen` | 0.57.1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| `writeable` | 0.6.4 | Unicode-3.0 |
| `x11` | 2.21.0 | MIT |
| `x11-dl` | 2.21.0 | MIT |
| `yoke` | 0.8.4 | Unicode-3.0 |
| `yoke-derive` | 0.8.4 | Unicode-3.0 |
| `zbus` | 5.19.0 | MIT |
| `zbus_macros` | 5.19.0 | MIT |
| `zbus_names` | 4.3.5 | MIT |
| `zcheapstr` | 1.4.0 | MIT |
| `zerocopy` | 0.8.64 | BSD-2-Clause OR Apache-2.0 OR MIT |
| `zerocopy-derive` | 0.8.64 | BSD-2-Clause OR Apache-2.0 OR MIT |
| `zerofrom` | 0.1.8 | Unicode-3.0 |
| `zerofrom-derive` | 0.1.8 | Unicode-3.0 |
| `zerotrie` | 0.2.5 | Unicode-3.0 |
| `zerovec` | 0.11.9 | Unicode-3.0 |
| `zerovec-derive` | 0.11.7 | Unicode-3.0 |
| `zlib-rs` | 0.6.8 | Zlib |
| `zmij` | 1.0.23 | MIT |
| `zvariant` | 5.15.1 | MIT |
| `zvariant_derive` | 5.15.1 | MIT |
| `zvariant_utils` | 4.2.0 | MIT |

<!-- END GENERATED cargo-inventory -->

<!-- BEGIN GENERATED gradle-runtime-inventory (python3 core/scripts/check-licenses.py --write-notices --gradle-report ide-plugin/build/reports/runtime-licenses.json; checked by ./gradlew checkRuntimeLicenses) -->
### IDE プラグインの実行時クラスパス（Gradle `runtimeClasspath` の全 4 件）

| アーティファクト | 版 | ライセンス（SPDX） |
| --- | --- | --- |
| `com.google.code.gson:gson` | 2.14.0 | Apache-2.0 |
| `com.google.errorprone:error_prone_annotations` | 2.48.0 | Apache-2.0 |
| `org.jetbrains:annotations` | 13.0 | Apache-2.0 |
| `org.jetbrains.kotlin:kotlin-stdlib` | 2.4.21 | Apache-2.0 |

<!-- END GENERATED gradle-runtime-inventory -->

## 連絡先

ライセンスや帰属表示に関する指摘は <https://github.com/shinma06/android-replay-buffer/issues> へお願いします。
