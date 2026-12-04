# Android Replay Buffer (ARB)

Records the last moments of an Android device's screen, logcat, taps and timing, and saves them on demand. Rust core daemon (`arbd`) + CLI/MCP (`arb-cli`) + tray (`arb-tray`), an Android `device-agent`, and a Compose/Jewel Android Studio plugin (`ide-plugin`) share one daemon and one save path. Product facts: `docs/` (REQ / SPEC / VER, checked by `sara`).

## Layout

- `core/` — Rust workspace (`arbd`, `arb-cli`, `arb-tray`, `arb-core`, `arb-os`, `arb-adb`, `arb-media`, `arb-storage`) and `core/scripts/` (verify, license check, packaging, player matrix).
- `device-agent/` — on-device companion (`build.sh`, host protocol tests).
- `ide-plugin/` — Kotlin Gradle build: `client-core` (pure client library) + the IDE plugin (Compose/Jewel).
- `docs/` — requirements, specs, verification records, testing plans. `docs/sara.toml` is the traceability root.
- `fixtures/` — read-only legacy schema 3/4 bundle fixtures. `third-party/scrcpy/` — pinned Apache-2.0 scrcpy-server and the audio patch.
- `.github/workflows/` — `ci.yml` (checks + `early` prerelease), `release.yml` (stable tag release). `core/scripts/release_manifest.py` is the single source of the release title, body and 5-asset set for both.

## Build and test

```bash
./core/scripts/verify.sh                                   # fmt, clippy -D warnings, test, license (zero GPL/AGPL), RS-1..RS-7, pdd-check, sara --strict, REQ coverage, MCP stdio schemas (pinned Python venv)
./device-agent/build.sh --with-scrcpy-audio                # needs ANDROID_HOME with android-37.2 + build-tools
cargo build --manifest-path core/Cargo.toml --release -p arbd -p arb-cli -p arb-tray
(cd ide-plugin && ./gradlew test buildPlugin)              # needs JDK 27; bundles core/target/release + device-agent/build when present
```

Passing tests does not mean IDE/device acceptance; say which was verified and which was not (USB device, macOS/Windows IDE, emulator).

## Work

Entire Trails drive the change; GitHub runs CI and publishes releases. Always pass `--repo gh/shinma06/android-replay-buffer` to `entire trail` commands when `origin` goes through a proxy.

- Tasks are trails. One task → one branch → one trail, created with `entire trail create --branch <branch> --base <base> --title "<type>: <日本語の要約>" --body "..."`. `develop` is the integration line, `main` is stable.
- `entire trail ci-pr <n>` opens a draft PR; retitle it to the trail title, keep the `<!-- entire-shadow-pr -->` marker, write the summary, then `entire trail ready <n>`.
- Review with `codex review --base <base>`; post real issues with `entire trail finding add` (when none, add one `--severity low` finding saying so and resolve it). Fix real findings and resolve the rest with a reason, in both `entire trail finding list <n>` and the GitHub review threads.
- Merge with `entire trail merge <n>` once gates pass (findings, required checks, up to date). Never `--force`. Merge on Entire, not on GitHub. Afterwards close the trail with `entire trail update <n> --status closed`.
- Required CI check names are fixed by repository rulesets: `test`, `os-parity (macos-latest)`, `os-parity (windows-latest)`. Do not rename those jobs.
- GitHub Releases hold exactly two releases: the latest Stable (`main`, annotated tag `vX.Y.Z`, `--latest`) and the rolling `early` (`develop`, `--prerelease --latest=false`). `-alpha`/`-beta`/`-rc` tags are not supported; `release.yml` deletes older Releases (never the Git tags) after publishing.
- `early` follows `develop` (CI `early` job); never edit it by hand. Stable releases are annotated tags `vX.Y.Z` on `main` (SemVer) after VM IDE/emulator acceptance; each needs `docs/releases/vX.Y.Z.md` (from `docs/releases/TEMPLATE.md`).
- Release titles: `Android Replay Buffer vX.Y.Z` / `Android Replay Buffer Early (<base>-dev.<sha7>)`. Assets are always 5: `arb-ide-plugin-<ver>.zip`, `arb-{macos-arm64,linux-x86_64,windows-x86_64}-<ver>.zip`, `SHA256SUMS.txt`. Change titles, body or assets only in `release_manifest.py` / `package_distribution.py` and update `verify_release_bundle.py` and the workflows in the same PR.
- Support floor: Android 9 (API 28)+ core guaranteed (API 28–32 degrade audio cleanly to `audio=false` / `Unavailable`), Android 13 (API 33)+ recommended for audio capture/playback (non-muting `audio_source=playback audio_dup=true`, SPEC-03), API ≤ 27 unsupported (non-blocking warning). IDE plugin targets Android Studio Rabbit (2026.2 / IntelliJ `262.9437.185`–`262.*`); older Android Studio and VS Code/Cursor use native `arb-tray` + `arb-cli` + MCP.
- Proceed on reversible decisions and report them; stop only for public exposure, data deletion, billing, credentials, or anything a platform gate requires.

## Before every code change or bug fix

Read the [state ownership and invariants](docs/specs/README.md#ownership), the [change impact matrix](docs/specs/README.md#impact), and the [corresponding PDD evidence](docs/specs/README.md#evidence) before editing. Trace the affected row from its state owner through each listed consumer. For a bug, identify the violated invariant and check or add its proof or regression case first. For a contract change, update the specification, shared rows, and affected proof or test expectations first. Verify the same boundary through the affected layers before calling the change complete.

## PDD-first quality assurance

- Assurance is Verus-first and organised by app layer × cross-layer seam, not by tool (canonical definition: [`docs/proofs/tcb-axioms.md`](docs/proofs/tcb-axioms.md) §1; Verus workflow: [`docs/pdd/README.md`](docs/pdd/README.md)).
  - **Layers**: A `arb-verified` (pure kernels, Verus unbounded proofs, AL-4) · B `arb-core` · C engines/OS/IO/DEX · D `arbd` · E UX (IDE, tray) / AX (CLI, MCP) · F 3-OS distribution. Stack harnesses whose failure modes are orthogonal: Verus, Kani (`f64`, byte parsers, finite tables, light cross-checks of Verus kernels), Stateright, Miri, Proptest fault injection, shared JSON tables, Konsist/`RS-*`, real-process and real-device checks.
  - **Seams** (each needs its own proof): X1 Layer A ↔ B/C/D (S2C joining, guarded by `RS-7`), X2 Rust ↔ Kotlin/MCP/process, X3 real device, real pixels and outside-AX end-to-end, X4 source ↔ 3-OS artifacts (`release-gate.yml`).
  - **Bug fixes and logic changes**: first ask whether the logic is pure integer/sequence/state. If so, promote it to `arb-verified` (Verus proof + `docs/pdd/INTENT-*.md` + a mutant that reproduces the bug) and have production code only delegate to it. Wrappers must keep calling their kernel and never re-implement it (`check-architecture.py` `RS-7`, self-test with `--self-test`).
  - **Test bloat brake**: do not add exhaustive unit tests for functions Verus already proves for arbitrary length. Keep unit tests for OS/IPC/FS boundaries, one regression per past bug, representative smoke, and performance. Every Kani harness is required. Promote a timed-out harness to Verus, narrow it to an explicit domain and keep it required, or record the assumption as a TCB axiom (`docs/proofs/tcb-axioms.md` §2.6).
- For states, reasons, and selection rules interpreted by both languages, update the relevant rows in `docs/specs/*-table.json` first. Run Rust `pdd_contract_tables` and Kotlin `PddContractTablesTest` / `PddUiFeedbackContractTest`.
- Project structured GC, forget, save, and disk-state responses through the shared policies and formatters. Display every nonempty result bucket with its count and use `savedBundleId` for save success, including `failed_retryable` responses (KON-7).
- Surface JSON-RPC business errors as operation failures while connected. Mark the daemon disconnected on transport failures and on MethodNotFound (-32601), which signals an outdated daemon.

## Rules

- IDE icons are owned by meaning in `ArbIcons`. Change a design there once. Tool Window, Studio, Settings, actions, menus, notifications, and XML descriptors must use the same entry for the same operation.

- Zero GPL/AGPL dependencies (`core/scripts/check-licenses.py`). Third-party code must be permissively licensed and recorded in the relevant `NOTICE`.
- Behaviour is identical on Linux, macOS and Windows. OS-specific code lives only in the per-OS implementations selected at a single OS-detection point (`arb-os`, `HostOs` in `client-core`); callers never branch on the OS. Tests must not skip by OS unless they exercise a truly OS-only facility.
- GUI, CLI and MCP behaviour stays identical; a change to one surface updates the others and the relevant `docs/` spec.
- Legacy schema 3/4 bundles are read-only (`arb-storage`); never write or migrate them in place.
- Do not publish recordings, logcat, raw diagnostics or credentials.
- User-facing text (PRs, UI, docs) is Japanese; agent-only instructions are English.
- Entire records agent sessions. In every new worktree run `entire-agent-devin bootstrap --checkpoint-repo shinma06/entire-checkpoints` (Devin) so checkpoints go only to the private `checkpoints` remote, never `origin`. After each push upload them: `entire checkpoint list --outgoing --json | python3 -c "import sys,json;print(' '.join(c['checkpoint_id']+'@'+c['commit'] for c in json.load(sys.stdin).get('checkpoints',[])))" | xargs -r entire checkpoint push`. To pick up earlier work, run `entire checkpoint explain <id>` with the `Entire-Checkpoint` trailer of its commits.
