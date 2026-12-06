package io.github.shinma06.arb.state

/**
 * What a plain (non stack-trace) log row says about *where it was printed from*: class/file name
 * candidates derived from the `tag`, and the stable literal fragments of the message (the parts a
 * `Log.d("...")` call site must contain verbatim, with every dynamic value stripped).
 */
data class SourceQuery(
    val rawTag: String?,
    /** Class / file base-name candidates, best first (e.g. `MainActivity`). */
    val tagCandidates: List<String>,
    /** Up to [LogSourceQueryExtractor.MAX_LITERALS] stable fragments, longest (most specific) first. */
    val literals: List<String>,
    /** Logcat level letter (`V`/`D`/`I`/`W`/`E`/`F`) or `null`. */
    val level: String?,
    val packageName: String?,
) {
    /** `true` when the message is 100% dynamic and only the tag can locate the source. */
    val isTagOnly: Boolean get() = literals.isEmpty()

    /** `true` when neither tag nor literal can drive a search. */
    val isEmpty: Boolean get() = tagCandidates.isEmpty() && literals.isEmpty()
}

/**
 * Pure Kotlin extraction of [SourceQuery] (design 28 §1.5 Tier 2). The IDE-side resolver feeds the
 * result to PSI word search and scores candidates with [rankSourceCandidates].
 */
object LogSourceQueryExtractor {
    const val MAX_LITERALS: Int = 3
    const val MIN_LITERAL_LENGTH: Int = 4
    private const val MAX_TAG_CANDIDATES: Int = 4
    private const val MAX_MESSAGE_CHARS: Int = 2_000
    private const val SEPARATOR: Char = '\u0000'

    private val UUID_REGEX = Regex("[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}")
    private val ISO_TIME_REGEX = Regex("\\d{4}-\\d{2}-\\d{2}[T ]\\d{2}:\\d{2}(:\\d{2}([.,]\\d+)?)?(Z|[+-]\\d{2}:?\\d{2})?")
    private val CLOCK_TIME_REGEX = Regex("\\b\\d{1,2}:\\d{2}:\\d{2}([.,]\\d+)?\\b")
    private val HEX_PREFIXED_REGEX = Regex("\\b0[xX][0-9a-fA-F]+\\b")
    private val LONG_HEX_REGEX = Regex("\\b(?=[0-9a-fA-F]*\\d)(?=[0-9a-fA-F]*[a-fA-F])[0-9a-fA-F]{6,}\\b")
    private val KEY_VALUE_REGEX = Regex("([A-Za-z_][\\w.\\-]*)=(\"[^\"]*\"|'[^']*'|\\{[^}]*}|\\[[^\\]]*]|[^\\s,;)\\]}]*)")
    private val NUMBER_REGEX = Regex("[-+]?\\d+([.,]\\d+)*")
    private val STACK_LINE_REGEX = Regex("^\\s*(at\\s|Caused by:|Suppressed:|\\.\\.\\.\\s*\\d+\\s+more)")
    private val EXCEPTION_HEADER_REGEX = Regex("^\\s*([\\w.$]+)(Exception|Error|Throwable)(:|\\s*$)")
    /** Quoted spans are interpolated values at the call site (`"... \"$file\" ..."`); apostrophes inside words are not quotes. */
    private val QUOTED_REGEX = Regex("\"[^\"\\r\\n]*\"|(?<![\\p{L}\\p{N}_])'[^'\\r\\n]{0,120}'(?![\\p{L}\\p{N}_])|「[^」\\r\\n]*」|『[^』\\r\\n]*』")
    private val IDENTIFIER_REGEX = Regex("^[A-Za-z_][A-Za-z0-9_]*$")
    private val PACKAGE_LIKE_REGEX = Regex("^[A-Za-z_][A-Za-z0-9_]*(\\.[A-Za-z_][A-Za-z0-9_]*)+$")

    fun extract(tag: String?, message: String?, level: String?, packageName: String?): SourceQuery {
        val cleanLevel = level?.trim()?.firstOrNull()?.uppercaseChar()?.takeIf { it.isLetter() }?.toString()
        return SourceQuery(
            rawTag = tag?.trim()?.takeIf { it.isNotEmpty() && it != "-" },
            tagCandidates = extractTagCandidates(tag),
            literals = extractLiterals(message),
            level = cleanLevel,
            packageName = packageName?.trim()?.takeIf { it.isNotEmpty() },
        )
    }

    /**
     * Normalises a tag into class/file name candidates:
     * dotted tags contribute their last segment (and the FQN itself), `Foo/Bar` / `Foo:Bar` /
     * `[Foo]` contribute each token, and `snake_case` / `kebab-case` also yield `CamelCase`.
     */
    fun extractTagCandidates(tag: String?): List<String> {
        val raw = tag?.trim().orEmpty().trim('[', ']', '(', ')', '"', '\'', '<', '>', ' ')
        if (raw.isEmpty() || raw == "-") return emptyList()
        val out = LinkedHashSet<String>()
        fun add(candidate: String) {
            val c = candidate.trim()
            if (c.length < 2 || c.all { it.isDigit() }) return
            if (IDENTIFIER_REGEX.matches(c) || PACKAGE_LIKE_REGEX.matches(c)) out.add(c)
        }

        val tokens = raw.split('/', ':', ' ', ',', '|', '#', '@').map { it.trim('[', ']', '(', ')', '.', '$', '_', '-') }
            .filter { it.isNotEmpty() }
        for (token in tokens) {
            if (PACKAGE_LIKE_REGEX.matches(token)) {
                val last = token.substringAfterLast('.')
                add(last.substringBefore('$'))
                add(token)
            } else {
                for (sub in token.split('.')) addWithCamelVariant(sub.substringBefore('$'), ::add)
            }
            if (out.size >= MAX_TAG_CANDIDATES * 2) break
        }
        return out.take(MAX_TAG_CANDIDATES)
    }

    private fun addWithCamelVariant(identifier: String, add: (String) -> Unit) {
        val trimmed = identifier.trim('_', '-')
        if (trimmed.isEmpty()) return
        if ('_' in trimmed || '-' in trimmed) {
            val camel = trimmed.split('_', '-').filter { it.isNotEmpty() }
                .joinToString("") { part -> part.replaceFirstChar { it.uppercaseChar() } }
            add(trimmed.replace('-', '_'))
            add(camel)
        } else {
            add(trimmed)
        }
    }

    /**
     * A throwable header line (`java.lang.IllegalStateException: boom`, `FooException`). Only a
     * fully-qualified class name, or a name directly followed by a stack frame, counts: an app
     * message such as `PaymentError: card declined` is ordinary log text and must stay searchable.
     */
    private fun isExceptionHeader(line: String, next: String?): Boolean {
        val m = EXCEPTION_HEADER_REGEX.find(line) ?: return false
        if ('.' in m.groupValues[1]) return true
        return next != null && STACK_LINE_REGEX.containsMatchIn(next)
    }

    /**
     * Stable literal fragments of [message]: stack/exception lines and every dynamic value
     * (UUID, ISO/clock time, hex, `key=value` value part, quoted spans, numbers) are replaced by a separator;
     * the remaining text segments of length >= [MIN_LITERAL_LENGTH] (containing a letter) are
     * returned longest first (ties by appearance), at most [MAX_LITERALS], without duplicates.
     */
    fun extractLiterals(message: String?): List<String> {
        if (message.isNullOrBlank()) return emptyList()
        val bounded = if (message.length > MAX_MESSAGE_CHARS) message.substring(0, MAX_MESSAGE_CHARS) else message
        val kept = StringBuilder(bounded.length)
        val lines = bounded.lines()
        for ((i, line) in lines.withIndex()) {
            if (STACK_LINE_REGEX.containsMatchIn(line) || isExceptionHeader(line, lines.getOrNull(i + 1))) continue
            if (kept.isNotEmpty()) kept.append(SEPARATOR)
            kept.append(line)
        }
        var text = kept.toString()
        text = UUID_REGEX.replace(text, SEPARATOR.toString())
        text = ISO_TIME_REGEX.replace(text, SEPARATOR.toString())
        text = CLOCK_TIME_REGEX.replace(text, SEPARATOR.toString())
        text = HEX_PREFIXED_REGEX.replace(text, SEPARATOR.toString())
        // `key=value`: keep `key=` (it is part of the source literal), drop the value.
        text = KEY_VALUE_REGEX.replace(text) { m -> m.groupValues[1] + "=" + SEPARATOR }
        // Remaining quoted spans ("settings.json", 'alice', 「名前」) are dynamic values too.
        text = QUOTED_REGEX.replace(text, SEPARATOR.toString())
        text = LONG_HEX_REGEX.replace(text, SEPARATOR.toString())
        text = NUMBER_REGEX.replace(text, SEPARATOR.toString())

        val seen = LinkedHashSet<String>()
        for (segment in text.split(SEPARATOR)) {
            val s = segment.trim { it.isWhitespace() || it == ',' || it == ';' || it == '(' || it == ')' || it == '[' || it == ']' || it == '{' || it == '}' }
            if (s.length < MIN_LITERAL_LENGTH || s.none { it.isLetter() }) continue
            seen.add(s)
        }
        // Stable sort: longest first, appearance order preserved among equals.
        return seen.withIndex().sortedWith(compareByDescending<IndexedValue<String>> { it.value.length }.thenBy { it.index })
            .take(MAX_LITERALS).map { it.value }
    }
}

// ---------------------------------------------------------------------------------------------
// Candidate ranking
// ---------------------------------------------------------------------------------------------

/** How a candidate relates to the log row. [EXACT] outranks [TAG_ONLY] by construction. */
enum class SourceMatchKind {
    /** The candidate line contains at least one stable message literal. */
    EXACT,

    /** Only the class / tag constant matched (message was dynamic or not found in the file). */
    TAG_ONLY,
}

/**
 * One file/line proposed by PSI search. [lineText] is the source line (when a specific line is
 * proposed); [declaredPackage] is the candidate file's Kotlin/Java `package` (or `null`).
 */
data class SourceCandidate(
    val filePath: String,
    val lineNumber: Int? = null,
    val lineText: String? = null,
    val declaredPackage: String? = null,
) {
    val fileName: String get() = filePath.substringAfterLast('/').substringAfterLast('\\')
    val baseName: String get() = fileName.substringBeforeLast('.')
}

data class RankedSourceCandidate(
    val candidate: SourceCandidate,
    val score: Int,
    val kind: SourceMatchKind,
)

/** Scoring weights; exposed so tests pin the documented priority order. */
object SourceCandidateScoring {
    const val EXACT_BASE: Int = 1_000
    const val PACKAGE_EXACT: Int = 120
    const val PACKAGE_SUB: Int = 80
    const val PACKAGE_PATH: Int = 60
    const val TAG_FILE_EXACT: Int = 100
    const val TAG_LITERAL_IN_LINE: Int = 70
    const val LOG_CALL_SAME_LEVEL: Int = 60
    const val LOG_CALL_OTHER_LEVEL: Int = 20
    const val LITERAL_PER_CHAR: Int = 2
    const val LITERAL_CHAR_CAP: Int = 60
    const val HAS_LINE_NUMBER: Int = 10
    const val DEFAULT_TIE_MARGIN: Int = 15

    private val LOG_CALL_REGEX = Regex("""\b(?:Log|Timber|logger|log|Logger|LOG)\s*\.\s*([a-zA-Z]+)\s*\(""")

    internal fun levelOfMethod(method: String): String? = when (method.lowercase()) {
        "v", "verbose", "trace", "finest", "finer" -> "V"
        "d", "debug", "fine", "config" -> "D"
        "i", "info" -> "I"
        "w", "warn", "warning" -> "W"
        "e", "error", "severe", "wtf" -> "E"
        "f", "fatal" -> "F"
        else -> null
    }

    internal fun logCallLevels(lineText: String): List<String> {
        val levels = ArrayList<String>(2)
        for (m in LOG_CALL_REGEX.findAll(lineText)) levelOfMethod(m.groupValues[1])?.let { levels.add(it) }
        return levels
    }

    fun score(query: SourceQuery, candidate: SourceCandidate): RankedSourceCandidate {
        var score = 0
        val line = candidate.lineText

        // Message literal found on the candidate line -> an exact output site.
        var literalScore = 0
        if (line != null) {
            for (lit in query.literals) {
                if (line.contains(lit)) literalScore += minOf(lit.length, LITERAL_CHAR_CAP) * LITERAL_PER_CHAR
            }
        }
        val kind = if (literalScore > 0) SourceMatchKind.EXACT else SourceMatchKind.TAG_ONLY
        if (kind == SourceMatchKind.EXACT) score += EXACT_BASE + literalScore

        // Tag matches the file name or appears as a quoted literal on the line.
        val base = candidate.baseName
        if (query.tagCandidates.any { it.equals(base, ignoreCase = false) }) {
            score += TAG_FILE_EXACT
        } else if (query.tagCandidates.any { it.equals(base, ignoreCase = true) }) {
            score += TAG_FILE_EXACT / 2
        }
        val raw = query.rawTag
        if (line != null && raw != null && (line.contains("\"$raw\"") || query.tagCandidates.any { line.contains("\"$it\"") })) {
            score += TAG_LITERAL_IN_LINE
        }

        // Log-call on the line, with the same severity as the log row.
        if (line != null) {
            val levels = logCallLevels(line)
            if (levels.isNotEmpty()) {
                score += if (query.level != null && query.level in levels) LOG_CALL_SAME_LEVEL else LOG_CALL_OTHER_LEVEL
            }
        }

        // Package agreement (declared package, or the path segments).
        val pkg = query.packageName
        if (pkg != null) {
            val declared = candidate.declaredPackage
            score += when {
                declared != null && declared == pkg -> PACKAGE_EXACT
                declared != null && (declared.startsWith("$pkg.") || pkg.startsWith("$declared.")) -> PACKAGE_SUB
                pkg.replace('.', '/') in candidate.filePath.replace('\\', '/') -> PACKAGE_PATH
                else -> 0
            }
        }

        if (candidate.lineNumber != null && candidate.lineNumber > 0) score += HAS_LINE_NUMBER
        return RankedSourceCandidate(candidate, score, kind)
    }
}

/**
 * Orders [candidates] best first. Duplicates (same path + line) are collapsed. Order is fully
 * deterministic: score desc, then kind (Exact before TagOnly), line present, shorter path,
 * path, line.
 */
fun rankSourceCandidates(query: SourceQuery, candidates: List<SourceCandidate>): List<RankedSourceCandidate> {
    if (candidates.isEmpty()) return emptyList()
    val unique = LinkedHashMap<Pair<String, Int?>, SourceCandidate>(candidates.size * 2)
    for (c in candidates) unique.putIfAbsent(c.filePath to c.lineNumber, c)
    return unique.values.map { SourceCandidateScoring.score(query, it) }
        .sortedWith(
            compareByDescending<RankedSourceCandidate> { it.score }
                .thenBy { it.kind.ordinal }
                .thenBy { if (it.candidate.lineNumber != null) 0 else 1 }
                .thenBy { it.candidate.filePath.length }
                .thenBy { it.candidate.filePath }
                .thenBy { it.candidate.lineNumber ?: Int.MAX_VALUE },
        )
}

/** Candidates that are effectively tied with the best one (same [SourceMatchKind], within [tieMargin]). */
fun topTierSourceCandidates(
    ranked: List<RankedSourceCandidate>,
    tieMargin: Int = SourceCandidateScoring.DEFAULT_TIE_MARGIN,
): List<RankedSourceCandidate> {
    val top = ranked.firstOrNull() ?: return emptyList()
    return ranked.takeWhile { it.kind == top.kind && top.score - it.score <= tieMargin }
}

/**
 * `true` when the UI must ask which candidate to open: at least two candidates tie for the top
 * tier. An [SourceMatchKind.EXACT] hit that outscores everything else jumps directly.
 */
fun shouldPromptDisambiguation(
    ranked: List<RankedSourceCandidate>,
    tieMargin: Int = SourceCandidateScoring.DEFAULT_TIE_MARGIN,
): Boolean = topTierSourceCandidates(ranked, tieMargin).size >= 2
