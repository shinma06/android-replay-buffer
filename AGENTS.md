# Android Replay Buffer (ARB)

Records the last minutes of an Android device (screen, audio, logcat, taps) and saves them on demand. One per-user daemon `arbd` is the single writer; Android Studio, `arb-cli`, `arb-tray` and MCP (`arb-cli mcp`) are clients of it. Rust workspace in `core/`, device agent in `device-agent/`, plugin in `ide-plugin/` (`client-core` = pure Kotlin client).

## Build and test

```bash
./core/scripts/verify.sh                                # all Rust, structure, license, traceability and MCP gates
cargo test --manifest-path core/Cargo.toml --workspace
(cd ide-plugin && ./gradlew test)                       # JDK 25+
```

Passing tests is not device or IDE acceptance: say what you verified and what you did not.

## Product judgments no check can make for you

- ARB is a passive flight recorder. It never operates the device and never changes device settings.
- Humans and agents share one `arbd`. MCP may read, save and export; anything that changes state a human manages (recording, device choice, settings, trash/restore/GC/forget, save-job recovery) is human-only (IDE, `arb-tray`, `arb-cli`) and is classified `human` in `core/scripts/check-architecture.py`.
- A published bundle is WORM: its files never change after publish. Everything mutable about a bundle (leases, trash state, edit sessions) lives in the external catalog (`catalog.sqlite`). Legacy schema 3/4 bundles are read-only everywhere.
- Under disk pressure, protect finished bundles and pinned/retryable data first: stop new capture instead of deleting.
- Be honest about uncertainty: return `null`/`unverified` instead of a guessed 0 or "complete"; disclose clock offsets, never rewrite timestamps; quarantine data you cannot time-align.
- The same daemon result must mean the same thing in the IDE, the CLI and MCP. When a state, reason, warning or info code is shown on more than one surface, put its meaning in the shared tables `docs/specs/*-table.json` (read by Rust and Kotlin tests) and render it from there instead of hard-coding it per surface.
- IDE and human CLI text is Japanese; MCP text is concise English.
- Pure integer/sequence/state decisions belong in `arb-verified` (Verus proof + mutant that reproduces the bug); production wrappers only delegate.
- Ask before anything that publishes data, deletes user data, costs money or touches credentials. Never commit recordings, logcat or credentials.
