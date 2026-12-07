package io.github.shinma06.arb

/** One small source file, the place it claims to live, and the rule that must judge it. */
internal class Fixture(val name: String, val rel: String, val rule: (List<Source>) -> List<String>, text: String) {
    val text: String = text.trimIndent() + "\n"
}

/**
 * Sources that the KON rules must reject, one bypass per file, and controls that every rule must
 * accept. Each rejected fixture is a shape the earlier line-and-regex rules let through: a line
 * that starts with `*`, a declaration the regex could not read, a file allow-listed by its name
 * alone, a projection named in a comment, and so on.
 */
internal object ArchitectureFixtures {
    private const val PKG = "src/main/kotlin/io/github/shinma06/arb"
    private const val UI = "$PKG/ui"
    private const val IDE = "$PKG/ide"
    private const val CORE = "client-core/$PKG"
    private const val TEST = "src/test/kotlin/io/github/shinma06/arb"

    private const val ACTION_IMPORTS = """
        import com.intellij.openapi.actionSystem.ActionUpdateThread
        import com.intellij.openapi.actionSystem.AnAction
        import com.intellij.openapi.actionSystem.AnActionEvent
    """

    private fun kon1(name: String, text: String, rel: String = "$UI/Export.kt") = Fixture("KON-1 $name", rel, ArchitectureRules::kon1, text)
    private fun kon2(name: String, text: String, rel: String = "$IDE/Extra.kt") = Fixture("KON-2 $name", rel, ArchitectureRules::kon2, text)
    private fun kon3(name: String, text: String, rel: String = "$IDE/Panel.kt") = Fixture("KON-3 $name", rel, ArchitectureRules::kon3, text)
    private fun kon4(name: String, text: String, rel: String = "$IDE/Launcher.kt") = Fixture("KON-4 $name", rel, ArchitectureRules::kon4, text)
    private fun kon5(name: String, text: String) = Fixture("KON-5 $name", "$CORE/state/Extra.kt", ArchitectureRules::kon5ClientCorePurity, text)
    private fun kon6(name: String, text: String) = Fixture("KON-6 $name", "$UI/Labels.kt", ArchitectureRules::kon6, text)
    private fun kon7(name: String, text: String, rel: String = "$IDE/Feedback.kt") = Fixture("KON-7 $name", rel, ArchitectureRules::kon7, text)
    private fun kon8a(name: String, text: String) = Fixture("KON-8a $name", "$TEST/HostTest.kt", ArchitectureRules::kon8a, text)
    private fun kon8b(name: String, text: String, rel: String = "$IDE/Notify.kt") = Fixture("KON-8b $name", rel, ArchitectureRules::kon8b, text)
    private fun kon8c(name: String, text: String) = Fixture("KON-8c $name", "$TEST/WaitTest.kt", ArchitectureRules::kon8c, text)
    private fun kon8d(name: String, text: String, rel: String = "$IDE/ArbNotifications.kt") =
        Fixture("KON-8d $name", rel, ArchitectureRules::kon8d, text)

    val REJECTED: List<Fixture> = listOf(
        // ---- KON-1 ----
        kon1(
            "Path.writeText",
            """
            import java.nio.file.Path
            import kotlin.io.path.writeText
            fun export(target: Path, text: String) { target.writeText(text) }
            """,
        ),
        kon1("File.writeBytes", "fun export(target: java.io.File, bytes: ByteArray) = target.writeBytes(bytes)"),
        kon1("deleteRecursively", "fun clear(dir: java.io.File) { dir.deleteRecursively() }"),
        kon1(
            "GeneralCommandLine",
            """
            import com.intellij.execution.configurations.GeneralCommandLine
            fun devices() = GeneralCommandLine("adb", "devices").createProcess()
            """,
        ),
        kon1(
            "a spread argument on its own line",
            """
            fun run(args: List<String>) = listOf(
                *arrayOf(ProcessBuilder(args).start()),
            )
            """,
        ),
        kon1(
            "a call chained onto the next line",
            """
            import java.nio.file.Files
            import java.nio.file.Path
            fun export(target: Path, bytes: ByteArray) {
                Files
                    .write(target, bytes)
            }
            """,
        ),
        kon1("File.outputStream", "fun export(target: java.io.File, bytes: ByteArray) = target.outputStream().use { it.write(bytes) }"),
        kon1("Files.createDirectories", "fun prepare(dir: java.nio.file.Path) { java.nio.file.Files.createDirectories(dir) }"),
        kon1("RandomAccessFile", """fun open(path: String) = java.io.RandomAccessFile(path, "rw")"""),

        // ---- KON-2 ----
        kon2(
            "an object action",
            """
            $ACTION_IMPORTS
            object SaveNow : AnAction() {
                override fun actionPerformed(e: AnActionEvent) = Unit
            }
            """,
        ),
        kon2(
            "a constructor that takes a lambda",
            """
            $ACTION_IMPORTS
            class Run(private val block: () -> Unit) : AnAction() {
                override fun actionPerformed(e: AnActionEvent) = block()
            }
            """,
        ),
        kon2(
            "a super-interface listed first",
            """
            $ACTION_IMPORTS
            import com.intellij.openapi.project.DumbAware
            class Quiet : DumbAware, AnAction() {
                override fun actionPerformed(e: AnActionEvent) = Unit
            }
            """,
        ),
        kon2(
            "the override of the following private class",
            """
            $ACTION_IMPORTS
            class First : AnAction() {
                override fun actionPerformed(e: AnActionEvent) = Unit
            }

            private class Second : AnAction() {
                override fun getActionUpdateThread() = ActionUpdateThread.BGT
                override fun actionPerformed(e: AnActionEvent) = Unit
            }
            """,
        ),
        kon2(
            "a generic action",
            """
            $ACTION_IMPORTS
            class Typed<T> : AnAction() {
                override fun actionPerformed(e: AnActionEvent) = Unit
            }
            """,
        ),
        kon2(
            "a fully qualified base class",
            """
            import com.intellij.openapi.actionSystem.AnActionEvent
            class Full : com.intellij.openapi.actionSystem.AnAction() {
                override fun actionPerformed(e: AnActionEvent) = Unit
            }
            """,
        ),
        kon2(
            "an import alias for the base class",
            """
            import com.intellij.openapi.actionSystem.AnAction as Base
            import com.intellij.openapi.actionSystem.AnActionEvent
            class Aliased : Base() {
                override fun actionPerformed(e: AnActionEvent) = Unit
            }
            """,
        ),
        kon2(
            "a type alias for the base class",
            """
            $ACTION_IMPORTS
            typealias Base = AnAction
            class Aliased : Base() {
                override fun actionPerformed(e: AnActionEvent) = Unit
            }
            """,
        ),
        kon2(
            "an object expression",
            """
            $ACTION_IMPORTS
            fun build(): AnAction = object : AnAction() {
                override fun actionPerformed(e: AnActionEvent) = Unit
            }
            """,
        ),
        kon2(
            "a subclass that moves the update back to the EDT",
            """
            $ACTION_IMPORTS
            abstract class Base : AnAction() {
                override fun getActionUpdateThread() = ActionUpdateThread.BGT
            }
            class Leaf : Base() {
                override fun getActionUpdateThread() = ActionUpdateThread.EDT
                override fun actionPerformed(e: AnActionEvent) = Unit
            }
            """,
        ),
        kon2(
            "BGT named only in a block comment",
            """
            $ACTION_IMPORTS
            class Commented : AnAction() {
                /* override fun getActionUpdateThread() = ActionUpdateThread.BGT */
                override fun actionPerformed(e: AnActionEvent) = Unit
            }
            """,
        ),
        kon2(
            "BGT named only in a string",
            """
            $ACTION_IMPORTS
            class Quoted : AnAction() {
                val hint = "override fun getActionUpdateThread() = ActionUpdateThread.BGT"
                override fun actionPerformed(e: AnActionEvent) = Unit
            }
            """,
        ),
        kon2(
            "update(event) blocking on a future",
            """
            $ACTION_IMPORTS
            import java.util.concurrent.CompletableFuture
            class Probe(private val status: CompletableFuture<Boolean>) : AnAction() {
                override fun getActionUpdateThread() = ActionUpdateThread.BGT
                override fun update(event: AnActionEvent) {
                    event.presentation.isEnabled = status.get()
                }
                override fun actionPerformed(e: AnActionEvent) = Unit
            }
            """,
        ),
        kon2(
            "update blocking in runBlocking",
            """
            $ACTION_IMPORTS
            import kotlinx.coroutines.runBlocking
            class Probe(private val ready: suspend () -> Boolean) : AnAction() {
                override fun getActionUpdateThread() = ActionUpdateThread.BGT
                override fun update(e: AnActionEvent) {
                    e.presentation.isEnabled = runBlocking { ready() }
                }
                override fun actionPerformed(e: AnActionEvent) = Unit
            }
            """,
        ),
        kon2(
            "an expression-bodied update calling the daemon",
            """
            $ACTION_IMPORTS
            class Probe(private val service: ArbdDaemonService) : AnAction() {
                override fun getActionUpdateThread() = ActionUpdateThread.BGT
                override fun update(e: AnActionEvent) =
                    e.presentation.setEnabled(service.withClient { it.systemStatus() }.daemonVersion.isNotEmpty())
                override fun actionPerformed(e: AnActionEvent) = Unit
            }
            """,
        ),
        kon2(
            "a Compose view calling the daemon",
            """
            import androidx.compose.runtime.Composable
            @Composable
            fun StatusContent(service: ArbdDaemonService) {
                val status = service.withClient { it.systemStatus() }
                Label(status.daemonVersion)
            }
            """,
            rel = "$UI/StatusContent.kt",
        ),
        kon2(
            "a Compose view sleeping",
            """
            import androidx.compose.runtime.Composable
            @Composable
            fun WaitContent() {
                Thread.sleep(50)
            }
            """,
            rel = "$UI/WaitContent.kt",
        ),
        kon2("ProcessBuilder (cmd) with a space", "fun launch(cmd: List<String>) = ProcessBuilder (cmd).start()"),
        kon2(
            "GeneralCommandLine outside the owners",
            """
            import com.intellij.execution.configurations.GeneralCommandLine
            fun launch() = GeneralCommandLine("arbd").createProcess()
            """,
        ),
        kon2("Runtime.exec outside the owners", """fun launch() = Runtime.getRuntime().exec(arrayOf("arbd"))"""),
        kon2(
            "an owner's file name in another directory",
            "fun launch(cmd: List<String>) = ProcessBuilder(cmd).start()",
            rel = "$IDE/ArbdProcessManager.kt",
        ),

        // ---- KON-3 ----
        kon3("JPanel outside the Compose hosts", "fun host() = javax.swing.JPanel()"),
        kon3("JTextArea", "fun notes() = javax.swing.JTextArea()"),
        kon3("JToggleButton", """fun toggle() = javax.swing.JToggleButton("REC")"""),
        kon3("JBTextField", "fun field() = com.intellij.ui.components.JBTextField()"),
        kon3("JBCheckBox", """fun box() = com.intellij.ui.components.JBCheckBox("音声")"""),
        kon3("JFrame", "fun window() = javax.swing.JFrame()"),
        kon3(
            "a wildcard Swing import",
            """
            import javax.swing.*
            fun host(): JComponent? = null
            """,
        ),
        kon3(
            "a widget in a spread argument on its own line",
            """
            fun row() = listOf(
                *arrayOf(javax.swing.JButton("OK")),
            )
            """,
        ),

        // ---- KON-4 ----
        kon4(
            "SystemInfoRt",
            """
            import com.intellij.openapi.util.SystemInfoRt
            fun daemonName() = if (SystemInfoRt.isWindows) "arbd.exe" else "arbd"
            """,
        ),
        kon4("SystemInfo.OS_NAME", "fun osName() = com.intellij.openapi.util.SystemInfo.OS_NAME"),
        kon4("File.separatorChar", """fun backslashes() = java.io.File.separatorChar == '\\'"""),
        kon4("File.pathSeparatorChar compared", "fun semicolons() = java.io.File.pathSeparatorChar == ';'"),
        kon4("a concatenated property name", """fun osName() = System.getProperty("os" + ".name")"""),
        kon4(
            "a property name behind a constant",
            """
            private const val KEY = "os.name"
            fun osName() = System.getProperty(KEY)
            """,
        ),
        kon4("os.version", """fun osVersion() = System.getProperty("os.version")"""),
        kon4("System.getProperties", "fun all() = System.getProperties()"),
        kon4("a System::getProperty reference", "val read: (String) -> String? = System::getProperty"),
        kon4("the line separator", "fun crlf() = System.lineSeparator().length == 2"),
        kon4("the OS environment variable", """fun onWindows() = System.getenv("OS") != null"""),
        kon4(
            "HostOs members imported with a wildcard",
            """
            import io.github.shinma06.arb.ipc.HostOs
            import io.github.shinma06.arb.ipc.HostOs.*
            fun daemonName(os: HostOs) = when (os) {
                WINDOWS -> "arbd.exe"
                else -> "arbd"
            }
            """,
        ),
        kon4("HostOs.entries", "fun first() = io.github.shinma06.arb.ipc.HostOs.entries.first()"),
        kon4("a platform slug compared as text", """fun onLinux(bundleSlug: String) = bundleSlug == "linux""""),
        kon4(
            "detection in a file that only shares HostOs's name",
            """fun osName() = System.getProperty("os.name")""",
            rel = "$IDE/HostOs.kt",
        ),
        kon4(
            "branching in a file that only shares ArbPaths's name",
            """
            import io.github.shinma06.arb.ipc.HostOs
            fun daemonName(os: HostOs) = if (os == HostOs.WINDOWS) "arbd.exe" else "arbd"
            """,
            rel = "$IDE/ArbPaths.kt",
        ),

        // ---- KON-5 ----
        kon5("a fully qualified IDE class", """fun log() = com.intellij.openapi.diagnostic.Logger.getInstance("arb")"""),
        kon5("a fully qualified Swing class", "fun later(block: Runnable) = javax.swing.SwingUtilities.invokeLater(block)"),

        // ---- KON-6 ----
        kon6("another particle", """val label = "音声が非対応""""),
        kon6("another word for audio", """val label = "オーディオは非対応です""""),
        kon6("a concatenation", """val label = "音声は" + "非対応""""),
        kon6("a template in the middle", """val label = "音声は${'$'}{reason()}非対応""""),
        kon6("a word in between", """val label = "音声機能は非対応""""),
        kon6("the reverse order", """val label = "非対応: 音声""""),
        kon6("another word for unsupported", """val label = "音声キャプチャには未対応です""""),
        kon6("the bare word", """val label = "この端末は非対応""""),

        // ---- KON-7 ----
        kon7(
            "bundleGc in a property initialiser",
            """
            class Cleaner(private val client: ArbdRpcClient) {
                val gc = { client.bundleGc(dryRun = false) }
            }
            """,
        ),
        kon7(
            "saveTrigger in an init block",
            """
            class AutoSave(client: ArbdRpcClient) {
                init {
                    client.saveTrigger()
                }
            }
            """,
        ),
        kon7(
            "the projection named only in a comment",
            """
            fun clean(client: ArbdRpcClient) {
                // formatGcNotification(result)
                client.bundleGc(dryRun = false)
            }
            """,
        ),
        kon7(
            "the projection as a local variable name",
            """
            fun clean(client: ArbdRpcClient) {
                val formatGcNotification = client.bundleGc(dryRun = false)
            }
            """,
        ),
        kon7(
            "the projection named only in a string",
            """
            fun forget(client: ArbdRpcClient, ids: List<String>) {
                client.bundleForget(ids)
                println("formatForgetSummary(result)")
            }
            """,
        ),
        kon7(
            "savedBundleId as a local variable name",
            """
            fun save(client: ArbdRpcClient): String? {
                val savedBundleId = client.saveTrigger().job.id
                return savedBundleId
            }
            """,
        ),
        kon7(
            "saveRetry reported by job state",
            """
            fun retry(client: ArbdRpcClient, jobId: String): String {
                val res = client.saveRetry(jobId)
                return "再試行結果: ${'$'}{res.job.state}"
            }
            """,
        ),
        kon7(
            "saveRetarget reported by job state",
            """
            fun retarget(client: ArbdRpcClient, jobId: String, dir: String): String {
                val res = client.saveRetarget(jobId, dir)
                return "保存先変更後の結果: ${'$'}{res.job.state}"
            }
            """,
        ),
        kon7(
            "try with an empty catch",
            """
            fun trash(client: ArbdRpcClient, id: String) {
                try { client.bundleTrash(id) } catch (_: Throwable) {}
            }
            """,
        ),
        kon7(
            "try with a catch that only returns",
            """
            fun discard(client: ArbdRpcClient, id: String): Boolean {
                try {
                    client.saveDiscard(id)
                } catch (e: Exception) {
                    return false
                }
                return true
            }
            """,
        ),
        kon7(
            "runCatching with a nested block before the call",
            """
            fun restore(client: ArbdRpcClient, id: String, verbose: Boolean) {
                runCatching {
                    if (verbose) { println(id) }
                    client.bundleRestore(id)
                }
            }
            """,
        ),
        kon7("runCatching around saveScreenshot", "fun shot(client: ArbdRpcClient) = runCatching { client.saveScreenshot() }.getOrNull()"),
        kon7(
            "MessageDialogBuilder",
            """
            import com.intellij.openapi.project.Project
            import com.intellij.openapi.ui.MessageDialogBuilder
            fun confirm(project: Project) = MessageDialogBuilder.yesNo("削除", "削除しますか").ask(project)
            """,
            rel = "$UI/Confirm.kt",
        ),
        kon7(
            "Messages.show with a space before the arguments",
            """
            import com.intellij.openapi.ui.Messages
            fun saved() = Messages.showInfoMessage ("保存しました", "ARB")
            """,
            rel = "$UI/Saved.kt",
        ),
        kon8a(
            "assumeTrue on the host OS",
            """
            import org.junit.jupiter.api.Assumptions.assumeTrue
            fun skipsOffMac() = assumeTrue(HostOs.detect() == HostOs.MACOS)
            """,
        ),
        kon8a(
            "assumeFalse on os.name across lines",
            """
            import org.junit.jupiter.api.Assumptions
            fun skipsOnWindows() = Assumptions.assumeFalse(
                System.getProperty("os.name").startsWith("Windows"),
            )
            """,
        ),
        kon8a(
            "EnabledOnOs annotation",
            """
            import org.junit.jupiter.api.condition.EnabledOnOs
            import org.junit.jupiter.api.condition.OS
            class HostTest { @EnabledOnOs(OS.LINUX) fun linuxOnly() {} }
            """,
        ),
        kon8a(
            "DisabledIfSystemProperty on os.name",
            """
            import org.junit.jupiter.api.condition.DisabledIfSystemProperty
            class HostTest { @DisabledIfSystemProperty(named = "os.name", matches = "Mac.*") fun notOnMac() {} }
            """,
        ),
        kon8b(
            "English notification title",
            """
            fun saved() = ArbNotificationSpec("Bundle saved successfully", content = "保存しました")
            """,
        ),
        kon8b(
            "English Jewel text as a named argument",
            """
            @Composable fun SaveLabel() = Text(text = "Save", style = bodyStyle())
            """,
            rel = "$UI/SaveLabel.kt",
        ),
        kon8b(
            "English action title next to a template",
            """
            $ACTION_IMPORTS
            class Save(val n: Int) : AnAction("Save ${'$'}n bundles")
            """,
        ),
        kon8b(
            "English presentation text assignment",
            """
            fun relabel(e: AnActionEvent) { e.presentation.text = "Open recordings" }
            """,
        ),
        kon8c(
            "Thread.sleep in a test",
            """
            fun waitsForTheDaemon() { Thread.sleep(100) }
            """,
        ),
        kon8c(
            "TimeUnit sleep in a test",
            """
            import java.util.concurrent.TimeUnit
            fun waits() = TimeUnit.MILLISECONDS.sleep(50)
            """,
        ),
        kon8c(
            "coroutine delay in a test",
            """
            import kotlinx.coroutines.delay
            suspend fun waits() { delay(50) }
            """,
        ),
        kon8d(
            "a hard-coded not_gc_managed branch in ArbNotifications",
            """
            fun unmanaged(codes: List<String>): String? = if ("not_gc_managed" in codes) "GC で自動削除されません" else null
            """,
        ),
        kon8d(
            "the unregister command spelled out in ArbNotifications",
            """
            fun hint(id: String) = "不要になったら arb-cli bundles forget ${'$'}id で登録を解除してください"
            """,
        ),
        kon8d(
            "a storageScope check in ArbNotifications",
            """
            fun notice(r: SaveOutcomeResponse): String? = if (r.storageScope == UNMANAGED) "管理外の保存先です" else null
            """,
        ),
        kon8d(
            "an infoCodes lookup in the Tool Window",
            """
            fun created(r: SaveOutcomeResponse) = r.infoCodes.orEmpty().contains(CODE)
            """,
            rel = "$UI/ArbToolWindowController.kt",
        ),
        kon8d(
            "a direct SaveInfoCodes lookup in the Tool Window",
            """
            import io.github.shinma06.arb.model.SaveInfoCodes
            fun notice(id: String) = SaveInfoCodes.ideText(SaveInfoCodes.NOT_GC_MANAGED, id)
            """,
            rel = "$UI/ArbToolWindowController.kt",
        ),
    )

    /** Shapes close to the bypasses that are correct, at the paths where they are allowed. */
    val ACCEPTED: List<Fixture> = listOf(
        Fixture(
            "a notification that renders client-core details and only mentions codes in comments",
            "$IDE/ArbNotifications.kt",
            ArchitectureRules::kon8d,
            """
            // not_gc_managed / storage_scope are decided in client-core; r.storageScope is not read here.
            fun saved(r: SaveOutcomeResponse) = "保存しました" + r.notificationDetails.orEmpty()
            """,
        ),
        Fixture(
            "client-core decides the unmanaged notice",
            "$CORE/model/Notices.kt",
            ArchitectureRules::kon8d,
            """
            fun notice(codes: List<String>, scope: String?) =
                if ("not_gc_managed" in codes) "arb-cli bundles forget <id> で登録を解除できます" else null
            """,
        ),
        Fixture(
            "comments and strings that only name the forbidden APIs",
            "$UI/Hints.kt",
            ArchitectureRules::kon1,
            """
            /**
             * Never ProcessBuilder, FileOutputStream or JButton here; Files.write stays in the daemon.
             * SystemInfo.isWindows and HostOs.WINDOWS are not consulted, and runCatching { bundleGc() }
             * or Messages.showInfoMessage would lose the outcome.
             */
            fun hint(): String = "ProcessBuilder / JButton / Files.write / HostOs.WINDOWS / System.getProperty は使いません"

            /* object Old : AnAction() { fun update(e: AnActionEvent) { future.get() } } */
            fun product(a: Int, b: Int) = a *
                b
            """,
        ),
        Fixture(
            "actions on BGT in every legal spelling",
            "$IDE/Actions.kt",
            ArchitectureRules::kon2,
            """
            $ACTION_IMPORTS
            class Block(private val cached: () -> Boolean) : AnAction() {
                override fun getActionUpdateThread(): ActionUpdateThread {
                    return ActionUpdateThread.BGT
                }
                override fun update(event: AnActionEvent) {
                    event.presentation.isEnabled = cached()
                }
                override fun actionPerformed(e: AnActionEvent) = Unit
            }
            abstract class Base : AnAction() {
                override fun getActionUpdateThread() = ActionUpdateThread.BGT
            }
            class Leaf : Base() {
                override fun actionPerformed(e: AnActionEvent) = Unit
            }
            object Single : Base() {
                override fun actionPerformed(e: AnActionEvent) = Unit
            }
            fun build(label: () -> String): AnAction = object : AnAction({ label() }) {
                override fun getActionUpdateThread() = ActionUpdateThread.BGT
                override fun actionPerformed(e: AnActionEvent) = Unit
            }
            """,
        ),
        Fixture(
            "a Compose view that only renders state",
            "$UI/StatusContent.kt",
            ArchitectureRules::kon2,
            """
            import androidx.compose.runtime.Composable
            @Composable
            fun StatusContent(state: StatusState, onSave: () -> Unit) {
                Label(state.items[0].title)
            }
            """,
        ),
        Fixture(
            "the Compose host panel in its own file",
            "$IDE/ArbToolWindowFactory.kt",
            ArchitectureRules::kon3,
            """
            import java.awt.BorderLayout
            import javax.swing.JComponent
            import javax.swing.JPanel
            fun host(content: JComponent): JComponent = JPanel(BorderLayout()).apply { add(content) }
            """,
        ),
        Fixture(
            "portable properties, ARB environment variables and PATH splitting",
            "$IDE/Lookup.kt",
            ArchitectureRules::kon4,
            """
            import java.io.File
            fun home(): String? = System.getProperty("user.home")
            fun dataDir(): String? = System.getenv("ARB_DATA_DIR")
            fun path(): List<String> = System.getenv("PATH").orEmpty().split(File.pathSeparatorChar)
            fun kind(): String = "windowed"
            """,
        ),
        Fixture(
            "OS branching inside an OS-owned file",
            "$CORE/ipc/ArbPaths.kt",
            ArchitectureRules::kon4,
            """
            fun runtimeDirName(os: HostOs) = when (os) {
                HostOs.WINDOWS -> "arb"
                HostOs.MACOS, HostOs.LINUX -> ".arb"
            }
            """,
        ),
        Fixture(
            "a process started by its owner",
            "$CORE/ipc/ArbdProcessManager.kt",
            ArchitectureRules::kon2,
            "fun launch(cmd: List<String>): Process = ProcessBuilder(cmd).start()",
        ),
        Fixture(
            "client-core using the JDK image types",
            "$CORE/shm/Frames.kt",
            ArchitectureRules::kon5ClientCorePurity,
            """
            import java.awt.image.BufferedImage
            fun blank(): BufferedImage = BufferedImage(1, 1, BufferedImage.TYPE_INT_ARGB)
            """,
        ),
        Fixture(
            "unsupported wording that is not about audio",
            "$IDE/Settings.kt",
            ArchitectureRules::kon6,
            """
            val readOnly = "この daemon では設定を変更できません（config.get 非対応）。"
            val restart = "実行中の arbd は安全な再起動に未対応です。"
            val audio = "音声"
            """,
        ),
        Fixture(
            "outcomes projected and failures reported",
            "$IDE/Feedback.kt",
            ArchitectureRules::kon7,
            """
            fun clean(client: ArbdRpcClient): String = formatGcNotification(client.bundleGc(dryRun = false))
            fun forget(client: ArbdRpcClient, ids: List<String>): String = formatForgetSummary(client.bundleForget(ids))
            fun save(client: ArbdRpcClient): String {
                val res = client.saveTrigger()
                return res.savedBundleId ?: "保存は完了していません: ${'$'}{res.job.state}"
            }
            fun retry(client: ArbdRpcClient, jobId: String): String? = client.saveRetry(jobId).savedBundleId
            fun trash(client: ArbdRpcClient, id: String, notify: (String) -> Unit) {
                try {
                    client.bundleTrash(id)
                } catch (e: Exception) {
                    notify(e.message ?: "失敗しました")
                }
            }
            """,
        ),
        Fixture(
            "Japanese UI text, product name, technical tokens and interpolation",
            "$IDE/Notify.kt",
            ArchitectureRules::kon8b,
            """
            fun saved(id: String, n: Int) = ArbNotificationSpec("ARB: 保存しました", content = "${'$'}id (${'$'}n)")
            @Composable fun About() { Text(text = "Android Replay Buffer"); Text("MP4"); Text(text = "${'$'}{n} / ${'$'}{n}", style = mono("Menlo")) }
            fun relabel(e: AnActionEvent) { e.presentation.text = "記録を開く" }
            val logTag = "ArbNotify"
            """,
        ),
        Fixture(
            "assumptions about the fixture, not the OS",
            "$TEST/FixtureTest.kt",
            ArchitectureRules::kon8a,
            """
            import org.junit.jupiter.api.Assumptions.assumeTrue
            fun needsTheBundle(bundle: java.io.File) = assumeTrue(bundle.exists(), "HostOs は見ません")
            // @EnabledOnOs(OS.MAC) is not used here
            """,
        ),
        Fixture(
            "waiting on a latch in a test and a delay in production",
            "$TEST/LatchTest.kt",
            ArchitectureRules::kon8c,
            """
            import java.util.concurrent.CountDownLatch
            import java.util.concurrent.TimeUnit
            fun waits(latch: CountDownLatch) = latch.await(5, TimeUnit.SECONDS)
            fun delay(ms: Long) = ms
            val label = "Thread.sleep(100) is not used"
            """,
        ),
    )
}
