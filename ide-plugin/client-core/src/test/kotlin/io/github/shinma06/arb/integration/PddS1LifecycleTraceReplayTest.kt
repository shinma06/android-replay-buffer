package io.github.shinma06.arb.integration

import com.google.gson.JsonElement
import com.google.gson.JsonParser
import io.github.shinma06.arb.ipc.ArbPaths
import io.github.shinma06.arb.ipc.ArbdProcessManager
import io.github.shinma06.arb.ipc.ArbdProcessManager.StartPlan
import io.github.shinma06.arb.ipc.ArbdRpcClient
import io.github.shinma06.arb.ipc.HostOs
import io.github.shinma06.arb.model.SystemHelloResponse
import org.junit.jupiter.api.BeforeAll
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestInstance
import org.junit.jupiter.api.io.TempDir
import java.io.File
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardOpenOption
import java.nio.file.attribute.FileTime
import java.time.Instant
import java.util.concurrent.TimeUnit
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue

/**
 * S1 shared-trace replay (X2 seam), IDE half: every trace of
 * `docs/specs/lifecycle-s1-traces.json` is driven through the real [ArbdProcessManager] against
 * real `arbd` and `arb-cli` processes, and the observation after each step is compared with the
 * one the Stateright model projected (`core/crates/arbd/tests/pdd_replay/s1_lifecycle.rs` replays
 * the same file on the daemon side).
 *
 * What runs for each model action:
 * - `SupervisorTick` / `HandoverRequest`: [ArbdProcessManager.planStart], the IDE's whole start
 *   decision, then [ArbdProcessManager.requestHandover] for a handover. At every step the version
 *   gate is probed as well: a plan may be an upgrade only when the running daemon is of an older
 *   build than the IDE.
 * - `Spawn` / `AcquireLock`: [ArbdProcessManager.spawnDaemon]. As on the Rust side the launch
 *   happens at `AcquireLock`, so the real single-instance lock is contended in trace order.
 * - `Dispose`: [ArbdProcessManager.closeLifecycle]. `Kill9`: this JVM plays the kernel and only
 *   closes the stdin pipe of the daemon that IDE launched. `ObserveEof` / `ChildExit` wait for
 *   the real process to stop serving and to exit.
 * - CLI and tray steps are the environment: the real `arb-cli daemon stop` / `daemon start`, an
 *   auto-start client (`arb-cli --auto-start status`) for a tray poll, and the launcher's
 *   owner-less `system.shutdown_for_handover` for the CLI upgrade.
 *
 * Two builds are two real binaries: the IDE A build is a copy of the built `arbd`; the IDE B
 * build is the same program with trailing bytes, a later mtime and therefore another content
 * digest, which is what `system.hello` `build_id` and the bundled-upgrade check compare.
 *
 * Outside this projection: running work (`busy`, a crash auto-save needs a device; the Rust replay
 * runs it), project windows and the tray (`ArbdDaemonService`), and the transient the blocking
 * calls never expose — between a parent's death and `ObserveEof` the model still shows the daemon
 * listening, so that window is taken from the trace and the exit is checked at `ChildExit`.
 */
@TestInstance(TestInstance.Lifecycle.PER_CLASS)
class PddS1LifecycleTraceReplayTest {
    private data class Action(val name: String, val arg: Int?) {
        override fun toString(): String = if (arg == null) name else "$name($arg)"
    }

    private data class DaemonObs(val phase: String, val owner: String, val parentBound: Boolean)

    private data class Obs(val daemons: List<DaemonObs?>, val lock: Int?, val stopRecorded: Boolean)

    private data class Step(val action: Action, val expect: Obs)

    private data class Trace(val name: String, val init: Int, val steps: List<Step>)

    /** The production code diverged from the model (as opposed to a broken harness). */
    private class Divergence(message: String) : AssertionError(message)

    /** Production deviations the replay must reject (fail-first counterexamples). */
    private enum class Drift {
        NONE,

        /** Pre-L-3 `connectOrSpawn`: a healthy standalone daemon is replaced only to bind it. */
        HEALTHY_STANDALONE_REPLACED,

        /** IDE exit also stops a daemon the IDE did not launch. */
        DISPOSE_STOPS_FOREIGN_DAEMON,

        /** The IDE launches its daemon without `--exit-on-stdin-eof`. */
        IDE_DAEMON_NOT_PARENT_BOUND,
    }

    private enum class Phase(val wire: String) {
        STARTING("starting"),
        LISTENING("listening"),
        SHUTTING_DOWN("shutting_down"),
    }

    private class Slot(val owner: String, val newBuild: Boolean) {
        var phase = Phase.STARTING
        var handle: ProcessHandle? = null
        var process: Process? = null

        /** The cause of its stop has landed (parent gone, stop or handover granted). */
        var stopDelivered = false

        /** `false` for a daemon that lost the lock election: it exits with an error. */
        var cleanExit = true
    }

    /** The two real builds and the client binary, prepared once for the class. */
    private class Builds(val dir: Path, val pluginDirs: List<Path>, val bundled: List<Path>, val cli: Path) {
        var runs = 0
    }

    private lateinit var builds: Builds

    @BeforeAll
    fun prepareTwoBuilds(@TempDir dir: Path) {
        val os = HostOs.detect()
        val root = System.getProperty("arb.repo.root") ?: error("arb.repo.root is not set")
        val built = ArbdProcessManager(
            paths = ArbPaths(dir.resolve("p-d"), dir.resolve("p-c"), dir.resolve("p-r")),
            searchRoot = Path.of(root),
        ).resolveDaemonBinary() ?: error("arbd binary not found; build core/target/{debug,release}/arbd first")
        val cli = built.resolveSibling(os.executableName("arb-cli"))
        check(Files.isRegularFile(cli)) {
            "$cli is missing: build it next to arbd (cargo build -p arbd -p arb-cli -p arb-tray)"
        }
        val slug = HostOs.platformBinSlug(os, HostOs.detectArch())
        val now = Instant.now()
        val pluginDirs = listOf("ide-a", "ide-b").map { dir.resolve(it) }
        val bundled = pluginDirs.mapIndexed { i, pluginDir ->
            val bin = pluginDir.resolve("native").resolve(slug).resolve(os.executableName("arbd"))
            Files.createDirectories(bin.parent)
            Files.copy(built, bin)
            // IDE B ships the newer build: other content (digest) and a later mtime.
            if (i == 1) Files.write(bin, "ARB-S1-NEWER-BUILD".toByteArray(), StandardOpenOption.APPEND)
            bin.toFile().setExecutable(true)
            Files.setLastModifiedTime(bin, FileTime.from(now.minusSeconds(if (i == 0) 120 else 60)))
            bin
        }
        builds = Builds(dir, pluginDirs, bundled, cli)
    }

    private companion object {
        const val WAIT_SECONDS: Long = 30L
        const val STOP_FILE = "arbd.stopped"

        fun loadTraces(): List<Trace> {
            val root = System.getProperty("arb.repo.root") ?: error("arb.repo.root is not set")
            val doc = JsonParser.parseString(File(root, "docs/specs/lifecycle-s1-traces.json").readText())
            return doc.asJsonArray.map { t ->
                val trace = t.asJsonObject
                Trace(
                    name = trace["name"].asString,
                    init = trace["init"].asInt,
                    steps = trace.getAsJsonArray("steps").map { s ->
                        Step(action(s.asJsonObject["action"]), obs(s.asJsonObject["expect"]))
                    },
                )
            }
        }

        private fun action(json: JsonElement): Action {
            if (json.isJsonPrimitive) return Action(json.asString, null)
            val (name, arg) = json.asJsonObject.entrySet().single()
            return Action(name, arg.asInt)
        }

        /** The Kotlin projection of a model observation: everything but `busy`. */
        private fun obs(json: JsonElement): Obs {
            val o = json.asJsonObject
            return Obs(
                daemons = o.getAsJsonArray("daemons").map { d ->
                    d.takeUnless { it.isJsonNull }?.asJsonObject?.let {
                        DaemonObs(it["phase"].asString, it["owner"].asString, it["parentBound"].asBoolean)
                    }
                },
                lock = o["lock"].takeUnless { it.isJsonNull }?.asInt,
                stopRecorded = o["stopRecorded"].asBoolean,
            )
        }
    }

    private class Prod(private val builds: Builds, init: Int, private val drift: Drift) : AutoCloseable {
        private val dir: Path = Files.createDirectories(builds.dir.resolve("run-${builds.runs++}"))
        private val paths = ArbPaths(dir.resolve("d"), dir.resolve("c"), dir.resolve("r"))
        private val ides = List(2) { i ->
            ArbdProcessManager(
                paths = paths,
                pluginDir = builds.pluginDirs[i],
                // The bundled binary is the only candidate, whatever the environment of this run.
                env = { key -> System.getenv(key).takeUnless { key.startsWith("ARB_DAEMON_") } },
                parentBound = drift != Drift.IDE_DAEMON_NOT_PARENT_BOUND,
            )
        }
        private val gone = BooleanArray(2)
        private val pendingSpawn = arrayOfNulls<Path>(2)
        private val slots = arrayOfNulls<Slot>(2)
        private var lock: Int? = null

        init {
            if (init == 1) {
                // A standalone daemon of the old build the CLI started before any IDE.
                startStandalone(newBuild = false)
                reveal(0)
            }
        }

        private fun hello(): SystemHelloResponse? = runCatching {
            ArbdRpcClient.connect(paths.ipcEndpoint(), paths.os).use { it.systemHello(false) }
        }.getOrNull()

        private fun freeSlot(): Int = slots.indexOfFirst { it == null }.also { check(it >= 0) { "no free daemon slot" } }

        private fun listening(): Int? = slots.indices.firstOrNull { slots[it]?.phase == Phase.LISTENING }

        private fun live(): Boolean = slots.any { it != null && it.phase != Phase.SHUTTING_DOWN }

        private var cliCaptureSeq: Int = 0

        private fun runCli(newBuild: Boolean, vararg args: String): Pair<Int, String> {
            val cmd = listOf(
                builds.cli.toString(),
                "--data-dir", paths.dataDir.toString(),
                "--cache-dir", paths.cacheDir.toString(),
                "--runtime-dir", paths.runtimeDir.toString(),
            ) + args
            // Capture stdout/stderr via a file rather than a pipe: on Windows, `arb-cli daemon start`
            // / `--auto-start` spawns a detached `arbd` grandchild that inherits ProcessBuilder's
            // stdout pipe write handle, which would otherwise block `inputStream.readText()` forever.
            Files.createDirectories(paths.cacheDir)
            val outFile = paths.cacheDir.resolve("s1-cli-${++cliCaptureSeq}.out")
            val pb = ProcessBuilder(cmd)
                .redirectErrorStream(true)
                .redirectOutput(outFile.toFile())
                .redirectInput(ProcessBuilder.Redirect.PIPE)
            pb.environment()["ARB_DAEMON_PATH"] = builds.bundled[if (newBuild) 1 else 0].toString()
            pb.environment().remove("ARB_DAEMON_BIN")
            // The client's default wait (5 s) is for a desktop; a loaded CI runner starts slower.
            pb.environment()["ARB_AUTO_START_TIMEOUT_MS"] = (WAIT_SECONDS * 1_000).toString()
            val process = pb.start()
            process.outputStream.close()
            if (!process.waitFor(WAIT_SECONDS * 2, TimeUnit.SECONDS)) {
                process.destroyForcibly().waitFor()
                error("arb-cli ${args.toList()} did not exit")
            }
            val out = Files.readString(outFile)
            return process.exitValue() to out
        }

        /** A CLI or tray auto-start: the real client launches `arbd` and waits for `system.hello`. */
        private fun startStandalone(newBuild: Boolean, vararg command: String = arrayOf("--auto-start", "status")) {
            val (exit, out) = runCli(newBuild, *command)
            check(exit == 0) { "arb-cli ${command.toList()} failed ($exit): $out" }
            val pid = hello()?.pid ?: error("arb-cli ${command.toList()} left no daemon")
            val slot = Slot("cli", newBuild)
            slot.handle = ProcessHandle.of(pid).orElseThrow()
            slots[freeSlot()] = slot
        }

        /** `AcquireLock` of a daemon a real client already launched: it must be the one serving. */
        private fun reveal(d: Int) {
            val slot = slots[d] ?: error("no daemon $d")
            check(hello()?.pid == slot.handle?.pid()) { "daemon $d is not the one serving" }
            slot.phase = Phase.LISTENING
            lock = lock ?: d
        }

        /** `AcquireLock` of an IDE daemon: launch it now and let the real lock decide. */
        private fun launch(d: Int) {
            val slot = slots[d] ?: error("no daemon $d")
            check(slots.none { it != null && it !== slot && it.phase == Phase.STARTING && it.handle != null }) {
                "not replayable: a CLI-started daemon already contends for the lock"
            }
            val i = slot.owner.removePrefix("ide").toInt()
            val process = ides[i].spawnDaemon(builds.bundled[i])
            slot.process = process
            slot.handle = process.toHandle()
            val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(WAIT_SECONDS)
            while (true) {
                if (hello()?.pid == process.pid()) {
                    slot.phase = Phase.LISTENING
                    lock = lock ?: d
                    return
                }
                if (!process.isAlive) {
                    slot.phase = Phase.SHUTTING_DOWN
                    slot.cleanExit = false
                    return
                }
                check(System.nanoTime() < deadline) { "daemon $d neither listens nor exits" }
                Thread.sleep(20)
            }
        }

        private fun parentGone(i: Int) {
            gone[i] = true
            pendingSpawn[i] = null
            slots.filterNotNull()
                .filter { it.owner == "ide$i" && it.phase == Phase.LISTENING }
                .forEach { it.stopDelivered = true }
        }

        /** The pre-L-3 rule: replace a healthy standalone daemon by a parent-bound one. */
        private fun replaceHealthyStandalone(i: Int, plan: StartPlan.Reuse) {
            val d = listening() ?: error("no listening daemon")
            val old = slots[d] ?: error("no daemon $d")
            check(ides[i].requestHandover(plan.connected, identityUpgrade = false)) { "handover refused" }
            check(old.handle?.onExit()?.get(WAIT_SECONDS, TimeUnit.SECONDS) != null) { "old daemon kept running" }
            slots[d] = Slot("ide$i", newBuild = i == 1)
            lock = null
            launch(d)
        }

        fun apply(action: Action) {
            val arg = action.arg ?: -1
            when (action.name) {
                // Project windows and the tray are `ArbdDaemonService`'s; work needs a device.
                "OpenProject", "CloseWindow", "ToggleTray", "TrayManualQuit", "TrayEof", "CliExit",
                "BeginSave", "FinishSave", "QueueCrash", "FinishCrash",
                -> Unit
                "SupervisorTick" -> when (val plan = ides[arg].planStart()) {
                    is StartPlan.Spawn -> pendingSpawn[arg] = plan.binary
                    is StartPlan.Reuse -> {
                        if (drift == Drift.HEALTHY_STANDALONE_REPLACED && !plan.connected.hello.parentBound) {
                            replaceHealthyStandalone(arg, plan)
                        } else {
                            plan.connected.client.close()
                        }
                    }
                    // The handover itself is the model's `HandoverRequest`.
                    is StartPlan.Upgrade -> plan.connected.client.close()
                    is StartPlan.Await -> Unit
                }
                "Spawn" -> {
                    val binary = pendingSpawn[arg] ?: error("the IDE did not decide to spawn")
                    pendingSpawn[arg] = null
                    check(binary == builds.bundled[arg]) { "IDE $arg would launch $binary" }
                    slots[freeSlot()] = Slot("ide$arg", newBuild = arg == 1)
                }
                "AcquireLock" -> if (slots[arg]?.handle != null) reveal(arg) else launch(arg)
                "HandoverRequest" -> {
                    val plan = ides[arg].planStart()
                    if (plan !is StartPlan.Upgrade) {
                        (plan as? StartPlan.Reuse)?.connected?.client?.close()
                        error("the IDE does not ask for a handover: $plan")
                    }
                    check(ides[arg].requestHandover(plan.connected, plan.identityUpgrade)) { "handover refused" }
                    val d = listening() ?: error("no listening daemon")
                    slots[d]?.let {
                        it.phase = Phase.SHUTTING_DOWN
                        it.stopDelivered = true
                    }
                    pendingSpawn[arg] = plan.binary
                }
                "Dispose" -> {
                    if (drift == Drift.DISPOSE_STOPS_FOREIGN_DAEMON) {
                        runCatching { ArbdRpcClient.connect(paths.ipcEndpoint(), paths.os).use { it.systemShutdown() } }
                    }
                    ides[arg].closeLifecycle()
                    parentGone(arg)
                }
                "Kill9" -> {
                    // The kernel closes the dead parent's pipe; no RPC, no signal.
                    ides[arg].managedDaemonProcess()?.outputStream?.close()
                    parentGone(arg)
                }
                "ObserveEof" -> {
                    val slot = slots[arg] ?: error("no daemon $arg")
                    check(slot.stopDelivered) { "the parent of daemon $arg is alive" }
                    val pid = slot.handle?.pid()
                    val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(WAIT_SECONDS)
                    while (slot.handle?.isAlive == true && hello()?.pid == pid && System.nanoTime() < deadline) {
                        Thread.sleep(20)
                    }
                    // A daemon that ignores the EOF keeps serving and is observed as such.
                    if (hello()?.pid == pid) slot.stopDelivered = false else slot.phase = Phase.SHUTTING_DOWN
                }
                "ChildExit" -> {
                    val slot = slots[arg] ?: error("no daemon $arg")
                    check(slot.phase == Phase.SHUTTING_DOWN) { "daemon $arg is still serving" }
                    val handle = slot.handle ?: error("daemon $arg was never launched")
                    check(runCatching { handle.onExit().get(WAIT_SECONDS, TimeUnit.SECONDS) }.isSuccess) {
                        "daemon $arg did not exit"
                    }
                    slot.process?.let { process ->
                        if ((process.exitValue() == 0) != slot.cleanExit) {
                            throw Divergence("daemon $arg exited with ${process.exitValue()}, clean=${slot.cleanExit}")
                        }
                    }
                    slots[arg] = null
                    if (lock == arg) lock = null
                }
                "CliUpgrade" -> {
                    val d = listening()
                    if (d == null) {
                        startStandalone(newBuild = true)
                    } else {
                        // What the upgrading launcher sends: a handover request without an owner.
                        val ok = ArbdRpcClient.connect(paths.ipcEndpoint(), paths.os).use { it.shutdownForHandover(null).ok }
                        check(ok) { "CLI handover refused" }
                        slots[d]?.let {
                            it.phase = Phase.SHUTTING_DOWN
                            it.stopDelivered = true
                        }
                    }
                }
                "CliDaemonStop" -> {
                    val d = listening()
                    val (exit, out) = runCli(newBuild = true, "daemon", "stop")
                    check((exit == 0) == (d != null)) { "arb-cli daemon stop exited with $exit: $out" }
                    if (d != null) {
                        slots[d]?.let {
                            it.phase = Phase.SHUTTING_DOWN
                            it.stopDelivered = true
                        }
                    }
                }
                "CliDaemonStart" -> {
                    check(slots.none { it?.phase == Phase.SHUTTING_DOWN }) { "not replayable: a daemon is still exiting" }
                    if (live()) {
                        val (exit, out) = runCli(newBuild = true, "daemon", "start")
                        check(exit == 0) { "arb-cli daemon start failed ($exit): $out" }
                    } else {
                        startStandalone(newBuild = true, "daemon", "start")
                    }
                }
                "AutoTrayTick" -> {
                    check(!live()) { "a daemon is live: the tray poll starts nothing" }
                    startStandalone(newBuild = true)
                }
                else -> error("$action is outside the replay projection")
            }
        }

        /**
         * The IDE's version gate on the state reached: an IDE plans an upgrade only for a daemon of
         * an older build than its own (the model's `dm.version >= ide.version` is healthy).
         */
        fun checkVersionGate() {
            val d = listening() ?: return
            val slot = slots[d] ?: return
            if (slot.stopDelivered) return
            for (i in ides.indices) {
                if (gone[i]) continue
                when (val plan = ides[i].planStart()) {
                    is StartPlan.Upgrade -> {
                        plan.connected.client.close()
                        val stale = !slot.newBuild && i == 1
                        if (!stale) throw Divergence("IDE $i plans to replace a healthy daemon: ${plan.reason}")
                    }
                    is StartPlan.Reuse -> plan.connected.client.close()
                    is StartPlan.Await, is StartPlan.Spawn -> Unit
                }
            }
        }

        fun observe(): Obs {
            val serving = hello()
            val daemons = slots.map { slot ->
                if (slot == null) return@map null
                val handle = slot.handle
                val bound = slot.owner != "cli"
                if (slot.phase != Phase.LISTENING || slot.stopDelivered) {
                    return@map DaemonObs(slot.phase.wire, slot.owner, bound)
                }
                if (handle == null || !handle.isAlive) return@map DaemonObs("exited", slot.owner, bound)
                if (serving == null || serving.pid != handle.pid()) return@map DaemonObs("not_serving", slot.owner, bound)
                val i = slot.owner.removePrefix("ide").toIntOrNull()
                val managed = i != null && ides[i].managedDaemonProcess()?.pid() == handle.pid()
                // The owner is the IDE holding its stdin pipe; the daemon reports the binding.
                val owner = if (i == null || managed || !serving.parentBound) slot.owner else "ide$i:unmanaged"
                DaemonObs(slot.phase.wire, owner, serving.parentBound)
            }
            return Obs(daemons, lock, Files.exists(paths.runtimeDir.resolve(STOP_FILE)))
        }

        override fun close() {
            ides.forEach { runCatching { it.closeLifecycle() } }
            runCatching { ArbdRpcClient.connect(paths.ipcEndpoint(), paths.os).use { it.systemShutdown() } }
            for (slot in slots.filterNotNull()) {
                val handle = slot.handle ?: continue
                if (runCatching { handle.onExit().get(WAIT_SECONDS, TimeUnit.SECONDS) }.isFailure) handle.destroyForcibly()
            }
        }
    }

    /** Replays every trace; returns the number of steps, or throws the first [Divergence]. */
    private fun replay(traces: List<Trace>, drift: Drift): Int {
        var steps = 0
        for (trace in traces) {
            Prod(builds, trace.init, drift).use { prod ->
                for ((i, step) in trace.steps.withIndex()) {
                    val at = "${trace.name} step $i (${step.action})"
                    try {
                        prod.apply(step.action)
                        val observed = prod.observe()
                        if (observed != step.expect) throw Divergence("expected ${step.expect}, got $observed")
                        prod.checkVersionGate()
                    } catch (e: Divergence) {
                        throw Divergence("$at: ${e.message}")
                    } catch (e: Exception) {
                        throw IllegalStateException("$at: ${e.message}", e)
                    }
                    steps++
                }
            }
        }
        return steps
    }

    @Test
    fun s1TracesReplayOnTheRealProcessManagerAndDaemons() {
        val traces = loadTraces()
        assertTrue(traces.size >= 9, "lifecycle-s1-traces.json lost traces: ${traces.map { it.name }}")
        val steps = replay(traces, Drift.NONE)
        assertEquals(traces.sumOf { it.steps.size }, steps)
        println("S1 Kotlin replay: ${traces.size} traces, $steps steps on ArbdProcessManager + arbd")
    }

    @Test
    fun driftedLifecyclesAreRejectedByTheReplay() {
        val traces = loadTraces()
        val reuse = "healthy-standalone-daemon-is-reused-and-outlives-the-ide"
        for ((drift, where) in listOf(
            Drift.HEALTHY_STANDALONE_REPLACED to "$reuse step 1 (SupervisorTick(0))",
            Drift.DISPOSE_STOPS_FOREIGN_DAEMON to "$reuse step 2 (Dispose(0))",
            Drift.IDE_DAEMON_NOT_PARENT_BOUND to "(AcquireLock(0))",
        )) {
            val failure = assertFailsWith<Divergence>("$drift must be rejected") { replay(traces, drift) }
            val message = failure.message.orEmpty()
            assertTrue(where in message && ": expected " in message, "$drift surfaced as: $message")
            println("$drift: $message")
        }
    }
}
