package io.github.shinma06.arb

import com.lemonappdev.konsist.api.declaration.KoClassDeclaration
import com.lemonappdev.konsist.api.declaration.KoFileDeclaration
import com.lemonappdev.konsist.api.declaration.KoFunctionDeclaration

/**
 * Views of one Kotlin source with every offset preserved, so a match in a view is a match at the
 * same place in the file.
 *
 * - [code]: comments blanked, string literals intact.
 * - [bare]: comments and the text of string literals blanked. A `${...}` template expression is
 *   code and stays.
 * - [strings]: the literal text of each string literal, template expressions left out.
 *
 * Comments are found by lexing, never by how a line starts: a line that begins with `*` (a spread
 * argument, a continued multiplication) is code.
 */
internal class KotlinSource(val text: String) {
    val code: String
    val bare: String
    val strings: List<String>

    init {
        val codeChars = text.toCharArray()
        val bareChars = text.toCharArray()
        val literals = mutableListOf<String>()
        Lexer(text, codeChars, bareChars, literals).code(0, stopAtBrace = false)
        code = String(codeChars)
        bare = String(bareChars)
        strings = literals
    }

    private class Lexer(
        private val text: String,
        private val code: CharArray,
        private val bare: CharArray,
        private val literals: MutableList<String>,
    ) {
        private val n = text.length

        private fun blank(target: CharArray, from: Int, to: Int) {
            for (i in from until minOf(to, n)) if (target[i] != '\n') target[i] = ' '
        }

        /** Lexes code from [start]; with [stopAtBrace] returns just past the `}` that closes it. */
        fun code(start: Int, stopAtBrace: Boolean): Int {
            var i = start
            var depth = 0
            while (i < n) {
                val c = text[i]
                when {
                    text.startsWith("//", i) -> {
                        val end = text.indexOf('\n', i).let { if (it < 0) n else it }
                        blank(code, i, end)
                        blank(bare, i, end)
                        i = end
                    }
                    text.startsWith("/*", i) -> {
                        var j = i + 2
                        var nesting = 1
                        while (j < n && nesting > 0) {
                            when {
                                text.startsWith("/*", j) -> { nesting++; j += 2 }
                                text.startsWith("*/", j) -> { nesting--; j += 2 }
                                else -> j++
                            }
                        }
                        blank(code, i, j)
                        blank(bare, i, j)
                        i = j
                    }
                    text.startsWith("\"\"\"", i) -> i = string(i, raw = true)
                    c == '"' -> i = string(i, raw = false)
                    c == '\'' -> {
                        val close = if (text.startsWith("\\", i + 1)) text.indexOf('\'', i + 3) else i + 2
                        if (close in (i + 2) until n && text[close] == '\'') {
                            blank(bare, i + 1, close)
                            i = close + 1
                        } else {
                            i++
                        }
                    }
                    c == '{' -> { depth++; i++ }
                    c == '}' -> {
                        if (stopAtBrace && depth == 0) return i + 1
                        depth--
                        i++
                    }
                    else -> i++
                }
            }
            return n
        }

        private fun string(start: Int, raw: Boolean): Int {
            var i = start + if (raw) 3 else 1
            var segment = i
            val literal = StringBuilder()
            while (i < n) {
                val c = text[i]
                when {
                    raw && text.startsWith("\"\"\"", i) -> {
                        var end = i
                        while (end < n && text[end] == '"') end++
                        blank(bare, segment, end - 3)
                        literal.append(text, i, end - 3)
                        literals += literal.toString()
                        return end
                    }
                    !raw && c == '\\' -> {
                        literal.append(text, i, minOf(i + 2, n))
                        i += 2
                    }
                    !raw && (c == '"' || c == '\n') -> {
                        blank(bare, segment, i)
                        literals += literal.toString()
                        return if (c == '"') i + 1 else i
                    }
                    c == '$' && text.startsWith("{", i + 1) -> {
                        blank(bare, segment, i)
                        i = code(i + 2, stopAtBrace = true)
                        segment = i
                    }
                    else -> {
                        literal.append(c)
                        i++
                    }
                }
            }
            blank(bare, segment, n)
            literals += literal.toString()
            return n
        }
    }
}

/** One source file of a scope: its path relative to the scope root and its lexed views. */
internal class Source(val rel: String, val file: KoFileDeclaration) {
    private val lexed by lazy { KotlinSource(file.text) }
    val code: String get() = lexed.code
    val bare: String get() = lexed.bare
    val strings: List<String> get() = lexed.strings
    val isUi: Boolean get() = "/arb/ui/" in rel
    val isClientCore: Boolean get() = rel.startsWith("client-core/")
    val isMain: Boolean get() = "src/main/kotlin/" in rel
    val isTest: Boolean get() = "src/test/kotlin/" in rel
}

/**
 * Layer-4 PDD (KON-1..KON-8d): architecture rules over the plugin and `client-core` sources. Every
 * rule takes the sources of a scope and returns the offenders, so the same rule runs on the
 * project and on the negative fixtures of [ArchitectureFixtures]. Allow-lists name a file by its
 * path, never by its name alone.
 */
internal object ArchitectureRules {
    private const val PKG = "src/main/kotlin/io/github/shinma06/arb"
    private const val CORE = "client-core/$PKG"
    const val HOST_OS = "$CORE/ipc/HostOs.kt"
    const val AUDIO_POLICY_TABLE = "$CORE/state/AudioPolicyTable.kt"
    const val DAEMON_SERVICE = "$PKG/ide/ArbdDaemonService.kt"
    private val OS_BRANCH_FILES = setOf(
        HOST_OS, "$CORE/ipc/ArbPaths.kt", "$CORE/ipc/LocalIpcTransport.kt", "$CORE/ipc/Win32NamedPipes.kt",
    )
    private val PROCESS_OWNERS = setOf(DAEMON_SERVICE, "$CORE/ipc/ArbdProcessManager.kt")

    /** The two files that host a Compose panel inside the IDE's Swing tree. */
    private val COMPOSE_HOSTS = setOf("$PKG/ide/ArbToolWindowFactory.kt", "$PKG/ide/ArbBundleFileEditor.kt")
    private val FEEDBACK_FILES = setOf("$PKG/ide/ArbActions.kt", "$PKG/ide/ArbNotifications.kt")

    private fun Regex.hits(text: String): Boolean = containsMatchIn(text)

    /** Index just past the `}` matching the `{` at [open] in comment- and literal-free text. */
    private fun blockEnd(bare: String, open: Int): Int {
        var depth = 0
        for (i in open until bare.length) {
            when (bare[i]) {
                '{' -> depth++
                '}' -> if (--depth == 0) return i + 1
            }
        }
        return bare.length
    }

    // ---- KON-1: UI never writes files, spawns processes or touches SQLite directly. ----

    private val UI_SIDE_EFFECTS = Regex(
        """\bFiles\s*\.\s*(write\w*|delete\w*|move|copy|create\w+|newOutputStream|newBufferedWriter|set\w+)\b""" +
            """|\b(FileOutputStream|FileWriter|RandomAccessFile|PrintWriter|BufferedWriter|FileChannel)\b""" +
            """|\b(ProcessBuilder|GeneralCommandLine|OSProcessHandler|CapturingProcessHandler|KillableProcessHandler|ExecUtil)\b""" +
            """|\bRuntime\s*\.\s*getRuntime\b|\bImageIO\s*\.\s*write\b|\bDriverManager\b|\bjavax?\s*\.\s*sql\b""" +
            """|\.\s*(writeText|writeBytes|appendText|appendBytes|writeLines|outputStream|bufferedWriter|printWriter""" +
            """|deleteRecursively|deleteExisting|deleteIfExists|copyTo|copyToRecursively|moveTo|createFile|createDirectory""" +
            """|createDirectories|createParentDirectories|createTempFile|createTempDirectory|mkdirs|mkdir|renameTo""" +
            """|setWritable|setExecutable|createProcess|exec)\s*\(""" +
            """|\.\s*delete\s*\(\s*\)""",
    )
    private val SQLITE = Regex("sqlite", RegexOption.IGNORE_CASE)

    fun kon1(sources: List<Source>): List<String> =
        sources.filter { it.isUi && (UI_SIDE_EFFECTS.hits(it.bare) || SQLITE.hits(it.code)) }.map { it.rel }

    // ---- KON-2: actions update on BGT; views and updates never block; process ownership. ----

    private val ACTION_BASES = setOf(
        "AnAction", "DumbAwareAction", "ToggleAction", "DumbAwareToggleAction", "ToggleOptionAction",
        "ActionGroup", "DefaultActionGroup", "ComboBoxAction", "CheckboxAction",
    )
    private val BGT = Regex("""\bActionUpdateThread\s*\.\s*BGT\b""")
    private val EDT = Regex("""\bActionUpdateThread\s*\.\s*EDT\b|\bOLD_EDT\b""")
    private val BLOCKING = Regex(
        """\bArbdRpcClient\b|\bProcessBuilder\b|\bGeneralCommandLine\b|\bwithClient\b|\brunBlocking\b""" +
            """|\bThread\s*\.\s*sleep\b|\b(Completable)?Future\b|\bCountDownLatch\b""" +
            """|\.\s*(waitFor|join|get|getNow|invokeAndWait|runProcessWithProgressSynchronously)\s*\(""",
    )
    private val SPAWN = Regex(
        """\bProcessBuilder\b|\bGeneralCommandLine\b|\bOSProcessHandler\b|\bCapturingProcessHandler\b""" +
            """|\bKillableProcessHandler\b|\bExecUtil\b|\bRuntime\s*\.\s*getRuntime\b|\.\s*createProcess\s*\(""",
    )
    private val OBJECT_EXPRESSION = Regex("""\bobject\s*:""")
    private val UPDATE_FUNCTION = Regex("""\bfun\s+update\s*\(\s*\w+\s*:\s*AnActionEvent\b""")

    private val IMPORT_ALIAS = Regex("""\bimport\s+([\w.]+)\s+as\s+(\w+)""")
    private val TYPE_ALIAS = Regex("""\btypealias\s+(\w+)(?:\s*<[^>]*>)?\s*=\s*([\w.]+)""")

    /** Alias -> the simple name it stands for, from every `import .. as` and `typealias`. */
    private fun aliases(sources: List<Source>): Map<String, String> = sources.flatMap { source ->
        IMPORT_ALIAS.findAll(source.bare).map { it.groupValues[2] to it.groupValues[1].substringAfterLast('.') } +
            TYPE_ALIAS.findAll(source.bare).map { it.groupValues[1] to it.groupValues[2].substringAfterLast('.') }
    }.toMap()

    private fun simpleName(written: String, aliases: Map<String, String>): String {
        var name = written.substringBefore('<').substringBefore('(').trim().substringAfterLast('.')
        repeat(4) { name = aliases[name] ?: return name }
        return name
    }

    /**
     * What a declaration says about its own update thread: `true` for BGT, `false` for anything
     * else, `null` when it does not override `getActionUpdateThread` at all.
     */
    private fun ownUpdateThread(functions: List<KoFunctionDeclaration>): Boolean? =
        functions.filter { it.name == "getActionUpdateThread" }.takeIf { it.isNotEmpty() }
            ?.all { KotlinSource(it.text).bare.let { body -> BGT.hits(body) && !EDT.hits(body) } }

    /** Index of the `{` that opens a body after [from], skipping braces inside `(...)`. */
    private fun bodyOpen(bare: String, from: Int): Int {
        var parens = 0
        for (i in from until bare.length) {
            when (bare[i]) {
                '(' -> parens++
                ')' -> parens--
                '{' -> if (parens == 0) return i
                ';' -> if (parens == 0) return -1
            }
        }
        return -1
    }

    /**
     * End of the expression whose `=` is at [assign]: the first line break outside any bracket
     * that neither follows an operator nor precedes a `.` / `?.` / `?:` continuation.
     */
    private fun expressionEnd(bare: String, assign: Int): Int {
        var depth = 0
        var i = assign + 1
        while (i < bare.length && bare[i].isWhitespace()) i++
        while (i < bare.length) {
            when (bare[i]) {
                '(', '{', '[' -> depth++
                ')', '}', ']' -> if (--depth < 0) return i
                '\n' -> if (depth == 0) {
                    val before = bare.substring(assign, i).trimEnd().last()
                    val after = bare.substring(i).trimStart().firstOrNull()
                    if (before !in "=+-*/%&|<>!?:,.(" && after != '.' && after != '?') return i
                }
            }
            i++
        }
        return bare.length
    }

    /** Every action class and object of [sources] (nested and local ones too), as `rel::name`. */
    fun actions(sources: List<Source>): List<String> = actionVerdicts(sources).map { it.first }

    private fun actionVerdicts(sources: List<Source>): List<Pair<String, Boolean>> {
        val classes = sources.flatMap { s -> s.file.classes(true, true).map { s to it } }
        val aliases = aliases(sources)
        fun KoClassDeclaration.parentNames(): List<String> = parents(false).map { simpleName(it.name, aliases) }
        // Project classes that are themselves actions, found to a fixed point by parent name.
        val actionClasses = ACTION_BASES.toMutableSet()
        do {
            val grew = classes.filter { (_, c) -> c.name !in actionClasses && c.parentNames().any { it in actionClasses } }
                .onEach { (_, c) -> actionClasses += c.name }
        } while (grew.isNotEmpty())
        val byName = classes.associate { (_, c) -> c.name to c }

        // A declaration's own override decides; without one, the nearest project base class does.
        fun inheritsBgt(parents: List<String>, seen: Set<String> = emptySet()): Boolean = parents.any { parent ->
            val base = byName[parent]
            base != null && parent !in seen &&
                (ownUpdateThread(base.functions(false, false)) ?: inheritsBgt(base.parentNames(), seen + parent))
        }

        val verdicts = mutableListOf<Pair<String, Boolean>>()
        for ((source, c) in classes) {
            val parents = c.parentNames()
            if (parents.none { it in actionClasses }) continue
            verdicts += "${source.rel}::${c.name}" to (ownUpdateThread(c.functions(false, false)) ?: inheritsBgt(parents))
        }
        for (source in sources) {
            for (o in source.file.objects(true)) {
                val parents = o.parents(false).map { simpleName(it.name, aliases) }
                if (parents.none { it in actionClasses }) continue
                verdicts += "${source.rel}::${o.name}" to (ownUpdateThread(o.functions(false, false)) ?: inheritsBgt(parents))
            }
            // Object expressions are not declarations: read `object : Base(..) { .. }` from the text.
            for (m in OBJECT_EXPRESSION.findAll(source.bare)) {
                val open = bodyOpen(source.bare, m.range.last + 1)
                if (open < 0) continue
                val parents = Regex("""[\w.]+""").findAll(source.bare.substring(m.range.last + 1, open))
                    .map { simpleName(it.value, aliases) }.toList()
                if (parents.none { it in actionClasses }) continue
                val body = source.bare.substring(open, blockEnd(source.bare, open))
                val own = if (Regex("""\bfun\s+getActionUpdateThread\b""").hits(body)) BGT.hits(body) && !EDT.hits(body) else null
                verdicts += "${source.rel}::object@${source.bare.take(m.range.first).count { it == '\n' } + 1}" to
                    (own ?: inheritsBgt(parents))
            }
        }
        return verdicts
    }

    fun kon2(sources: List<Source>): List<String> {
        val out = mutableListOf<String>()
        out += actionVerdicts(sources).filterNot { it.second }.map { "${it.first} (no ActionUpdateThread.BGT)" }
        out += sources.filter { it.rel.endsWith("Content.kt") && BLOCKING.hits(it.bare) }.map { "${it.rel} (blocking Compose view)" }
        for (source in sources) {
            val bare = source.bare
            // Every `update(<name>: AnActionEvent)`, whatever the parameter is called and wherever
            // it is declared (member, nested, local, object expression).
            val blocking = UPDATE_FUNCTION.findAll(bare).any { m ->
                val header = bare.indexOf(')', m.range.last)
                val open = bodyOpen(bare, header + 1)
                val expression = bare.indexOf('=', header)
                val body = when {
                    open < 0 && expression < 0 -> ""
                    open < 0 || (expression in 0 until open) -> bare.substring(expression, expressionEnd(bare, expression))
                    else -> bare.substring(open, blockEnd(bare, open))
                }
                BLOCKING.hits(body)
            }
            if (blocking) out += "${source.rel} (blocking AnAction.update)"
        }
        out += sources.filter { it.rel !in PROCESS_OWNERS && SPAWN.hits(it.bare) }.map { "${it.rel} (spawns a process)" }
        return out
    }

    /** `ArbdDaemonService` is an application-level service: the only owner of child processes. */
    fun daemonServiceIsApplicationScoped(sources: List<Source>): Boolean {
        val service = sources.singleOrNull { it.rel == DAEMON_SERVICE } ?: return false
        val annotation = service.file.classes(false, false).singleOrNull { it.name == "ArbdDaemonService" }
            ?.annotations?.singleOrNull { it.name == "Service" } ?: return false
        val arguments = KotlinSource(annotation.text).bare.substringAfter("Service")
        return "PROJECT" !in arguments && (arguments.isBlank() || arguments.replace(" ", "") == "()" || "Level.APP" in arguments)
    }

    // ---- KON-3: no Swing widgets regress into the Compose/Jewel UI. ----

    /** `JButton`, `JPanel`, `JBTextField`, ...: a Swing or platform widget class name. */
    private val WIDGET = Regex("""\bJB?[A-Z][a-z]\w*\b""")
    private val NOT_WIDGETS = setOf("JComponent", "JBColor", "JBUI", "JBUIScale", "JBInsets", "JBDimension", "JBFont")
    private val SWING_UI = Regex(
        """\bcom\s*\.\s*intellij\s*\.\s*ui\s*\.\s*(dsl|components)\b|\bjavax\s*\.\s*swing\s*\.\s*\*|\bDialogPanel\b""",
    )

    fun kon3(sources: List<Source>): List<String> = sources.filter { source ->
        val widgets = WIDGET.findAll(source.bare).map { it.value }.filterNot { it in NOT_WIDGETS }.toSet()
        val allowed = if (source.rel in COMPOSE_HOSTS) setOf("JPanel") else emptySet()
        (widgets - allowed).isNotEmpty() || SWING_UI.hits(source.bare)
    }.map { it.rel }

    // ---- KON-4: `HostOs` is the single OS detection point. ----

    private val OS_DETECTION = Regex(
        """\bSystemInfo\w*\b|\bSystemUtils\b|\bOperatingSystemMXBean\b|\bCpuArch\b""" +
            """|\bcom\s*\.\s*intellij\s*\.\s*util\s*\.\s*system\b|\bOS\s*\.\s*(CURRENT|Windows|macOS|Linux|FreeBSD|Other)\b""" +
            """|\bPlatform\s*\.\s*(is\w+|getOSType|RESOURCE_PREFIX)\b""" +
            """|\bFile\s*\.\s*separator(Char)?\b|\.\s*separator\b""" +
            """|\bFile\s*\.\s*pathSeparator(Char)?\s*[=!]=|[=!]=\s*File\s*\.\s*pathSeparator""" +
            """|\bSystem\s*::\s*getProperty\b|\bSystem\s*\.\s*(getProperties|lineSeparator)\b""",
    )
    private val GET_PROPERTY = Regex("""\bSystem\s*\.\s*getProperty\s*\(([^)]*)\)""")
    private val PORTABLE_PROPERTY = Regex(
        """\s*"(user\.home|user\.dir|java\.io\.tmpdir)"\s*""",
    )
    private val OS_ENVIRONMENT = Regex(
        """\b(getenv|env)\s*\(\s*"(OS|OSTYPE|WINDIR|windir|SystemRoot|SYSTEMROOT|ComSpec|COMSPEC|PROCESSOR_ARCHITECTURE""" +
            """|PROCESSOR_ARCHITEW6432|MSYSTEM|HOSTTYPE|MACHTYPE)"""",
    )
    private val OS_BRANCH = Regex(
        """\bHostOs\s*\.\s*(WINDOWS|MACOS|LINUX|entries|values|valueOf)\b|\bimport\s+[\w.]*\bHostOs\s*\.\s*[\w*]+""",
    )
    private val OS_NAME = Regex(
        """(linux|windows|win|win32|win64|macos|mac|mac ?os ?x|osx|darwin|freebsd)([-_ ][\w.]+)?""",
        RegexOption.IGNORE_CASE,
    )

    fun kon4(sources: List<Source>): List<String> {
        val out = mutableListOf<String>()
        for (source in sources) {
            if (source.rel != HOST_OS) {
                val property = GET_PROPERTY.findAll(source.code).any { !PORTABLE_PROPERTY.matches(it.groupValues[1]) }
                if (OS_DETECTION.hits(source.bare) || property) out += "${source.rel} (detection)"
            }
            if (source.rel !in OS_BRANCH_FILES) {
                val named = source.strings.any { OS_NAME.matches(it.trim()) }
                if (OS_BRANCH.hits(source.bare) || OS_ENVIRONMENT.hits(source.code) || named) out += "${source.rel} (branching)"
            }
        }
        return out
    }

    // ---- KON-5: `client-core` is IDE/UI-free and legacy IDE settings migration stays retired. ----

    private val IDE_OR_UI_PACKAGE = Regex(
        """\b(com\s*\.\s*intellij|org\s*\.\s*jetbrains\s*\.\s*jewel|androidx\s*\.\s*compose|javax\s*\.\s*swing)\b""",
    )
    private val LEGACY_SETTINGS = Regex("""\b(LegacyV1SettingsMigrator|ReplaySettingsStore)\b""")

    /** Imports and fully qualified uses alike: the package name itself may not appear in code. */
    fun kon5ClientCorePurity(sources: List<Source>): List<String> =
        sources.filter { it.isClientCore && IDE_OR_UI_PACKAGE.hits(it.bare) }.map { it.rel }

    fun kon5LegacySettings(sources: List<Source>): List<String> = sources.filter { LEGACY_SETTINGS.hits(it.code) }.map { it.rel }

    // ---- KON-6: audio "unsupported" wording is produced only by `AudioPolicyTable`. ----

    // User-facing text is Japanese; English exception messages are not labels.
    private val UNSUPPORTED = Regex("""非対応""")
    private val AUDIO = Regex("""音声|オーディオ""")
    private val UNSUPPORTED_SYNONYM = Regex("""非対応|未対応|対応していません|サポート(されて|して)いません|サポート外""")

    /** The one other message that says 非対応, and what it is about. It never mentions audio. */
    private val NON_AUDIO_UNSUPPORTED = listOf("config.get 非対応")

    fun unsupportedAudioWording(source: Source): Boolean = source.strings.any { literal ->
        val elsewhere = NON_AUDIO_UNSUPPORTED.fold(literal) { rest, known -> rest.replace(known, "") }
        UNSUPPORTED.hits(elsewhere) || (AUDIO.hits(literal) && UNSUPPORTED_SYNONYM.hits(literal))
    }

    fun kon6(sources: List<Source>): List<String> =
        sources.filter { it.rel != AUDIO_POLICY_TABLE && unsupportedAudioWording(it) }.map { it.rel }

    // ---- KON-7: structured outcomes always reach user feedback. ----

    /** RPC call -> the projection its caller must apply, as code (a call or a member access). */
    val PROJECTIONS: Map<String, Regex> = mapOf(
        "bundleGc" to Regex("""\bformatGcNotification\s*\("""),
        "bundleForget" to Regex("""\bformatForgetSummary\s*\("""),
        "saveTrigger" to Regex("""\.\s*savedBundleId\b"""),
        "saveLogs" to Regex("""\.\s*savedBundleId\b"""),
        "saveRetry" to Regex("""\.\s*savedBundleId\b"""),
        "saveRetarget" to Regex("""\.\s*savedBundleId\b"""),
    )
    private const val OUTCOME_RPC =
        "bundleGc|bundleForget|saveTrigger|saveLogs|saveScreenshot|saveRetry|saveRetarget|saveDiscard|bundleTrash|bundleRestore"
    private val OUTCOME_CALL = Regex("""\b($OUTCOME_RPC)\s*\(""")
    private val MODAL = Regex(
        """\bMessages(Ex)?\s*\.\s*\w+|\bMessageDialogBuilder\b|\bDialogWrapper\b|\bDialogBuilder\b|\bJOptionPane\b""" +
            """|\bConfirmationDialog\b|\.\s*showAndGet\s*\(|\bshowDialog\s*\(""",
    )
    private val RUN_CATCHING = Regex("""\brunCatching\s*\{""")
    private val TRY = Regex("""\btry\s*\{""")
    private val CATCH = Regex("""\s*catch\s*\([^)]*\)\s*\{""")

    /** A handler that does nothing with the failure: empty, or only a bare value or `return`. */
    private val INERT_HANDLER = Regex("""(return(@\w+)?)?\s*(null|Unit|false|true)?\s*;?""")

    /** Ranges of the non-local functions and the properties of [source], innermost last. */
    private fun declarationRanges(source: Source): List<IntRange> {
        val texts = source.file.functions(true, false).map { it.text } + source.file.properties(true).map { it.text }
        return texts.distinct().flatMap { text ->
            generateSequence(source.file.text.indexOf(text)) { at -> source.file.text.indexOf(text, at + 1) }
                .takeWhile { it >= 0 }.map { it until it + text.length }.toList()
        }
    }

    /** Callers of [rpc] in the plugin sources, each with whether it applies the projection. */
    fun projectionVerdicts(sources: List<Source>, rpc: String): List<Pair<String, Boolean>> {
        val call = Regex("""(?<!\bfun\s)\b$rpc\s*\(""")
        val projection = PROJECTIONS.getValue(rpc)
        return sources.filterNot { it.isClientCore }.flatMap { source ->
            val ranges = declarationRanges(source)
            call.findAll(source.bare).map { m ->
                val at = m.range.first
                val line = source.bare.take(at).count { it == '\n' } + 1
                val owner = ranges.filter { at in it }.minByOrNull { it.last - it.first }
                "${source.rel}:$line" to (owner != null && projection.hits(source.bare.substring(owner.first, owner.last + 1)))
            }.toList()
        }
    }

    fun kon7(sources: List<Source>): List<String> {
        val out = mutableListOf<String>()
        for (rpc in PROJECTIONS.keys) {
            out += projectionVerdicts(sources, rpc).filterNot { it.second }.map { "${it.first} ($rpc without its projection)" }
        }
        out += sources.filter { !it.isClientCore && (it.isUi || it.rel in FEEDBACK_FILES) && MODAL.hits(it.bare) }
            .map { "${it.rel} (modal feedback)" }
        for (source in sources) {
            val bare = source.bare
            val swallowedByRunCatching = RUN_CATCHING.findAll(bare).any { m ->
                OUTCOME_CALL.hits(bare.substring(m.range.last, blockEnd(bare, m.range.last)))
            }
            val swallowedByCatch = TRY.findAll(bare).any { m ->
                val tryEnd = blockEnd(bare, m.range.last)
                if (!OUTCOME_CALL.hits(bare.substring(m.range.last, tryEnd))) return@any false
                var at = tryEnd
                var swallowed = false
                while (true) {
                    val handler = CATCH.matchAt(bare, at) ?: break
                    val end = blockEnd(bare, handler.range.last)
                    if (INERT_HANDLER.matches(bare.substring(handler.range.last + 1, end - 1).trim())) swallowed = true
                    at = end
                }
                swallowed
            }
            if (swallowedByRunCatching || swallowedByCatch) out += "${source.rel} (swallowed outcome)"
        }
        return out
    }

    // ---- KON-8: what a test may assume, what the UI says, and how a test waits. ----

    /** Index of the bracket closing the one at [open] in comment- and literal-free text. */
    private fun closeOf(bare: String, open: Int): Int {
        var depth = 0
        for (i in open until bare.length) {
            when (bare[i]) {
                '(', '[', '{' -> depth++
                ')', ']', '}' -> if (--depth == 0) return i
            }
        }
        return bare.length - 1
    }

    private fun lineOf(text: String, at: Int): Int = text.take(at).count { it == '\n' } + 1

    /**
     * Per-file allowance: a file listed here may hold exactly that many sites (with the reason), a
     * file not listed none. A new site in a listed file fails, and so does a listed file whose sites
     * are gone (drop the stale entry).
     */
    private fun countedOffenders(
        sources: List<Source>,
        allowed: Map<String, Pair<Int, String>>,
        rule: String,
        sites: (Source) -> List<Int>,
    ): List<String> = sources.mapNotNull { source ->
        val lines = sites(source)
        val want = allowed[source.rel]?.first ?: 0
        when {
            lines.size == want -> null
            want == 0 -> "${source.rel}:${lines.joinToString(",")} ($rule)"
            else -> "${source.rel} ($rule: ${lines.size} site(s) at ${lines.joinToString(",")}, allow-list says $want)"
        }
    }

    // KON-8a: a test never skips itself on an OS. A test that exercises an OS-only facility is
    // listed, with that facility, by its path.

    val OS_ASSUMPTION_ALLOWED: Map<String, Pair<Int, String>> = mapOf(
        "client-core/src/test/kotlin/io/github/shinma06/arb/ipc/WindowsPipeSecurityTest.kt" to
            (1 to "Win32 token SID lookup and named-pipe DACLs exist only on Windows"),
    )
    private val ASSUMPTION = Regex("""\b(assumeTrue|assumeFalse|assumingThat|Assumptions\s*\.\s*\w+)\s*\(""")
    private val OS_REFERENCE = Regex(
        """\bHostOs\b|\bSystemInfo\w*\b|\bOS\s*\.\s*\w+|\bSystemUtils\b|\bPlatform\s*\.\s*is\w+""" +
            """|\bFile\s*\.\s*separator""",
    )
    private val OS_PROPERTY = Regex(""""os\.(name|arch)"""")
    private val OS_ANNOTATION = Regex("""@\s*(EnabledOnOs|DisabledOnOs)\b""")
    private val PROPERTY_ANNOTATION = Regex("""@\s*(EnabledIfSystemProperty|DisabledIfSystemProperty|EnabledIfEnvironmentVariable|DisabledIfEnvironmentVariable)\s*\(""")

    fun osAssumptionSites(source: Source): List<Int> {
        val out = mutableListOf<Int>()
        for (m in ASSUMPTION.findAll(source.bare)) {
            val open = m.range.last
            val close = closeOf(source.bare, open) + 1
            // Identifiers are read without strings and comments; the OS property is a string key.
            if (OS_REFERENCE.hits(source.bare.substring(open, close)) || OS_PROPERTY.hits(source.code.substring(open, close))) {
                out += lineOf(source.bare, open)
            }
        }
        out += OS_ANNOTATION.findAll(source.bare).map { lineOf(source.bare, it.range.first) }
        for (m in PROPERTY_ANNOTATION.findAll(source.bare)) {
            val open = m.range.last
            val args = source.code.substring(open, closeOf(source.bare, open) + 1)
            if (Regex(""""(os\.\w+|OS|OSTYPE)"""").hits(args)) out += lineOf(source.bare, open)
        }
        return out.sorted()
    }

    fun kon8a(sources: List<Source>): List<String> =
        countedOffenders(sources.filter { it.isTest }, OS_ASSUMPTION_ALLOWED, "OS-conditional test", ::osAssumptionSites)

    // KON-8b: user-facing text of the plugin is Japanese. A string literal handed straight to a
    // notification, a dialog, a Jewel text or an action presentation holds a CJK character, or is
    // only interpolation, digits, punctuation, the product name and the technical tokens below.

    val ALLOWED_ASCII_UI: Set<String> = setOf("Android Replay Buffer", "ARB", "MCP", "ADB", "CLI", "PNG", "MP4", "CSV", "JSON", "ID", "OK", "Aa", ".*")
    private val UI_CALL = Regex(
        """\b(ArbNotificationSpec|ArbNotificationActionSpec|Text|GroupHeader|Link|ExternalLink|CheckboxRow|RadioButtonRow""" +
            """|Tooltip|Messages\s*\.\s*\w+|AnAction|DumbAwareAction|ToggleAction|DumbAwareToggleAction)\s*\(""",
    )
    private val UI_ASSIGNMENT = Regex("""\b(presentation|templatePresentation)\s*\.\s*(text|description)\s*=(?!=)""")
    private val CJK = Regex("""[\u3000-\u30FF\u3400-\u4DBF\u4E00-\u9FFF\uF900-\uFAFF\uFF00-\uFFEF]""")
    private val SIMPLE_TEMPLATE = Regex("""\$[A-Za-z_][A-Za-z0-9_]*""")
    private val ESCAPE = Regex("""\\.""")

    /** True when [literal] (template expressions already removed) is English UI text. */
    fun englishUiText(literal: String): Boolean {
        if (CJK.hits(literal)) return false
        var rest = ESCAPE.replace(SIMPLE_TEMPLATE.replace(literal, " "), " ")
        for (token in ALLOWED_ASCII_UI.sortedByDescending { it.length }) {
            rest = Regex("""(?<![A-Za-z])${Regex.escape(token)}(?![A-Za-z])""").replace(rest, " ")
        }
        return Regex("[A-Za-z]").hits(rest)
    }

    /** Literals that start at bracket depth 0 of `code[from, to)`, template expressions removed. */
    private fun topLevelLiterals(code: String, from: Int, to: Int): List<Pair<Int, String>> {
        val out = mutableListOf<Pair<Int, String>>()
        var depth = 0
        var i = from
        while (i < to) {
            val c = code[i]
            when {
                c == '"' -> {
                    val raw = code.startsWith("\"\"\"", i)
                    val start = i
                    i += if (raw) 3 else 1
                    val text = StringBuilder()
                    while (i < to) {
                        if (raw && code.startsWith("\"\"\"", i)) { i += 3; break }
                        if (!raw && code[i] == '\\') { text.append(code, i, minOf(i + 2, to)); i += 2; continue }
                        if (!raw && code[i] == '"') { i++; break }
                        if (code[i] == '$' && code.startsWith("{", i + 1)) {
                            var braces = 0
                            while (i < to) {
                                if (code[i] == '{') braces++
                                if (code[i] == '}' && --braces == 0) { i++; break }
                                i++
                            }
                            text.append(' ')
                            continue
                        }
                        text.append(code[i])
                        i++
                    }
                    if (depth == 0) out += start to text.toString()
                    continue
                }
                c == '(' || c == '[' || c == '{' -> depth++
                c == ')' || c == ']' || c == '}' -> depth--
                c == '\'' -> {
                    val close = if (code.startsWith("\\", i + 1)) code.indexOf('\'', i + 3) else i + 2
                    if (close in (i + 2) until to && code[close] == '\'') { i = close + 1; continue }
                }
            }
            i++
        }
        return out
    }

    fun englishUiSites(source: Source): List<Int> {
        val out = mutableListOf<Int>()
        for (m in UI_CALL.findAll(source.bare)) {
            val open = m.range.last
            val close = closeOf(source.bare, open)
            topLevelLiterals(source.code, open + 1, close).filter { englishUiText(it.second) }
                .forEach { out += lineOf(source.bare, it.first) }
        }
        for (m in UI_ASSIGNMENT.findAll(source.bare)) {
            val end = source.bare.indexOf('\n', m.range.last).let { if (it < 0) source.bare.length else it }
            topLevelLiterals(source.code, m.range.last + 1, end).filter { englishUiText(it.second) }
                .forEach { out += lineOf(source.bare, it.first) }
        }
        return out.distinct().sorted()
    }

    fun kon8b(sources: List<Source>): List<String> =
        sources.filter { it.isMain && !it.isClientCore }.mapNotNull { source ->
            englishUiSites(source).takeIf { it.isNotEmpty() }?.let { "${source.rel}:${it.joinToString(",")} (English UI text)" }
        }

    // KON-8c: a test waits on an event, a latch or a clock it controls, not on a fixed sleep. The
    // listed files wait on real processes, real threads or wall-clock behaviour under test.

    val TEST_SLEEP_ALLOWED: Map<String, Pair<Int, String>> = mapOf(
        "client-core/src/test/kotlin/io/github/shinma06/arb/integration/ArbdParentBoundLifecycleTest.kt" to (1 to "a real arbd must stay alive while its parent lives; only elapsed time can show it did not exit"),
        "client-core/src/test/kotlin/io/github/shinma06/arb/integration/PddS1LifecycleTraceReplayTest.kt" to (2 to "polls real arbd processes for listen/exit under a deadline"),
        "client-core/src/test/kotlin/io/github/shinma06/arb/ipc/ArbdRpcClientTest.kt" to (2 to "a fake daemon that hangs or answers late so the client read timeout fires"),
        "client-core/src/test/kotlin/io/github/shinma06/arb/ipc/BundleLeaseControllerTest.kt" to (4 to "proves heartbeats stop and close() blocks; absence of an event needs elapsed time"),
        "client-core/src/test/kotlin/io/github/shinma06/arb/playback/AudioSyncPlayerBarrierTest.kt" to (1 to "deadline poll on the real audio pump thread"),
        "client-core/src/test/kotlin/io/github/shinma06/arb/playback/AudioSyncPlayerTest.kt" to (3 to "real audio pump thread: lets it run, then deadline polls for state"),
        "client-core/src/test/kotlin/io/github/shinma06/arb/playback/PlaybackControllerTest.kt" to (2 to "deadline polls on the real playback loop thread"),
        "client-core/src/test/kotlin/io/github/shinma06/arb/playback/PlaybackStateMachineTest.kt" to (1 to "deadline poll on the real playback loop thread"),
        "src/test/kotlin/io/github/shinma06/arb/ide/ArbDaemonServiceRegressionTest.kt" to (1 to "awaitTrue deadline poll on a real daemon process"),
        "src/test/kotlin/io/github/shinma06/arb/ide/ArbParentBoundLifecycleTest.kt" to (2 to "a real parent-bound arb-tray must stay alive; only elapsed time can show it did not exit"),
        "src/test/kotlin/io/github/shinma06/arb/ide/ArbT5IdeIntegrationTest.kt" to (5 to "deadline polls that drain the EDT until the controller state settles"),
        "src/test/kotlin/io/github/shinma06/arb/ide/ArbT7cStudioVfrAndLifecycleTest.kt" to (2 to "awaitCondition deadline poll and a fake process that exits late"),
        "src/test/kotlin/io/github/shinma06/arb/testsupport/ScriptedDaemon.kt" to (1 to "shared deadline poll helper for scripted daemons"),
        "src/test/kotlin/io/github/shinma06/arb/ui/ArbCatalogReconcileAndEmptyTrashTest.kt" to (1 to "deadline poll that drains the EDT"),
        "src/test/kotlin/io/github/shinma06/arb/ui/ArbStudioControllerOrderingTest.kt" to (1 to "proves no late log batch reorders the view; absence of an event needs elapsed time"),
        "src/test/kotlin/io/github/shinma06/arb/ui/ArbT6dUiGlueAuditTest.kt" to (3 to "deadline poll on the EDT and proofs that a debounced refresh does not fire"),
        "src/test/kotlin/io/github/shinma06/arb/ui/ArbUiMailboxAndDisposePropertyTest.kt" to (2 to "deadline polls for in-flight IPC calls on real threads"),
        "src/test/kotlin/io/github/shinma06/arb/ui/PddUiFeedbackContractTest.kt" to (1 to "deadline poll that drains the EDT"),
    )
    private val SLEEP = Regex("""\b(Thread|TimeUnit\s*\.\s*\w+)\s*\.\s*sleep\s*\(|(?<!\bfun\s)(?<![.\w])delay\s*\(""")

    fun sleepSites(source: Source): List<Int> = SLEEP.findAll(source.bare).map { lineOf(source.bare, it.range.first) }.toList()

    fun kon8c(sources: List<Source>): List<String> =
        countedOffenders(sources.filter { it.isTest }, TEST_SLEEP_ALLOWED, "fixed sleep in a test", ::sleepSites)

    // KON-8d: what a save outcome's storage scope and info codes mean is decided in client-core
    // (`SaveOutcomeResponse.notificationDetails` / `SaveInfoCodes`, checked against
    // `info_code_rows` of ui-feedback-contract-table.json). Plugin sources only render that text:
    // they never name a wire info code or scope, read `storageScope` / `infoCodes`, look text up in
    // `SaveInfoCodes` directly, or spell out the unregister command themselves.

    private val SAVE_OUTCOME_LITERAL = Regex("""not_gc_managed|created_dest_dir|video_static_hold|storage_scope|info_codes|bundles\s+forget""")
    private val SAVE_OUTCOME_FIELD = Regex("""\.\s*(storageScope|infoCodes)\b|\bSaveInfoCodes\b""")

    fun saveOutcomeSites(source: Source): List<Int> {
        // A match inside a string literal is text in `code` that `bare` has blanked.
        val literals = SAVE_OUTCOME_LITERAL.findAll(source.code)
            .filter { source.bare[it.range.first] == ' ' }
            .map { lineOf(source.bare, it.range.first) }
        val fields = SAVE_OUTCOME_FIELD.findAll(source.bare).map { lineOf(source.bare, it.range.first) }
        return (literals + fields).distinct().sorted().toList()
    }

    fun kon8d(sources: List<Source>): List<String> =
        sources.filter { it.isMain && !it.isClientCore }.mapNotNull { source ->
            saveOutcomeSites(source).takeIf { it.isNotEmpty() }
                ?.let { "${source.rel}:${it.joinToString(",")} (save-outcome meaning outside client-core)" }
        }
}
