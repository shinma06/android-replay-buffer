package io.github.shinma06.arb.state

/**
 * What the user asked to jump from. [target] is a Tier 1 (exact) location parsed from a stack frame,
 * `File.kt:NN`, crash marker or screen; [query] (plain app log rows) drives the Tier 2 search for
 * the line that printed the message. A request may carry both: Tier 2 runs when Tier 1 finds nothing.
 */
data class SourceJumpRequest(
    val target: SourceJumpTarget? = null,
    val query: SourceQuery? = null,
    /** Short label for messages (`LoginActivity.kt:42`, the tag, ...). */
    val label: String = target?.displayLabel ?: query?.rawTag ?: "",
) {
    val isResolvable: Boolean
        get() = target?.isResolvable == true || query?.isEmpty == false
}

/** A file known to the IDE index. [declaredPackage] is the `package` line, when known. */
data class SourceFileRef(val path: String, val declaredPackage: String? = null)

/** One source line found by a literal search. [lineNumber] is 1-based. */
data class SourceLineHit(val file: SourceFileRef, val lineNumber: Int, val lineText: String)

/**
 * The IDE index as seen by [SourceJumpPipeline]. Every call runs inside a smart-mode read action
 * on a background thread; implementations must bound their own work (the pipeline asks for at most
 * [SourceJumpPipeline.SEARCH_LIMIT] hits per literal).
 */
interface SourceIndex {
    /** Increases whenever the code changes; part of the cache key so edits invalidate results. */
    fun modificationCount(): Long

    fun findByClassFqn(fqn: String): List<SourceFileRef>

    fun findByFileName(fileName: String): List<SourceFileRef>

    fun findByShortClassName(shortName: String): List<SourceFileRef>

    /** Lines whose string literal contains [word] (project scope), at most [limit]. */
    fun searchStringLiteral(word: String, limit: Int): List<SourceLineHit>

    /** All lines of [file], or `null` when it cannot be read. */
    fun readLines(file: SourceFileRef): List<String>?
}

/** Result of the multi-tier resolution. */
sealed interface SourceJumpResolution {
    /** A single clear winner: open it directly. */
    data class Resolved(val candidate: SourceCandidate, val tier: Int) : SourceJumpResolution

    /** Two or more equally plausible places (best first): ask the user. */
    data class Ambiguous(val candidates: List<SourceCandidate>) : SourceJumpResolution

    data object NotFound : SourceJumpResolution
}

/** Bounded, thread-safe access-ordered LRU map. */
class BoundedLruCache<K : Any, V : Any>(val maxEntries: Int) {
    init {
        require(maxEntries >= 1) { "maxEntries must be >= 1, got $maxEntries" }
    }

    private val lock = Any()
    private val map = object : LinkedHashMap<K, V>(minOf(maxEntries, 64) * 2, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<K, V>?): Boolean = size > maxEntries
    }

    val size: Int get() = synchronized(lock) { map.size }

    operator fun get(key: K): V? = synchronized(lock) { map[key] }

    operator fun set(key: K, value: V) {
        synchronized(lock) { map[key] = value }
    }

    fun clear() = synchronized(lock) { map.clear() }
}

/**
 * Multi-tier, deterministic resolution of a log row to source code (design 28 §1.5).
 *
 * - **Tier 1** — exact: class FQN, `File.kt:NN`, short class name (stack frames, crash, screen).
 * - **Tier 2a** — files named like the log tag (or holding `"<tag>"`), searched for the line that
 *   contains a stable message literal.
 * - **Tier 2b** — the stable message literals searched directly as string literals (bounded).
 * - **Tier 2c** — fallback to the tag's class / `TAG` constant line when the message is dynamic.
 *
 * Results are ranked with [rankSourceCandidates]; a tie at the top becomes [SourceJumpResolution.Ambiguous].
 * A bounded LRU cache keyed by the request and [SourceIndex.modificationCount] avoids repeating searches
 * until the code changes.
 */
class SourceJumpPipeline(
    private val index: SourceIndex,
    cacheEntries: Int = CACHE_ENTRIES,
) {
    private val cache = BoundedLruCache<Any, SourceJumpResolution>(cacheEntries)

    val cacheSize: Int get() = cache.size

    fun resolve(request: SourceJumpRequest): SourceJumpResolution {
        val key = cacheKey(request, index.modificationCount())
        cache[key]?.let { return it }
        val result = compute(request)
        cache[key] = result
        return result
    }

    private data class CacheKey(
        val target: SourceJumpTarget?,
        val tag: String?,
        val literals: List<String>?,
        val level: String?,
        val packageName: String?,
        val modificationCount: Long,
    )

    private fun cacheKey(request: SourceJumpRequest, modificationCount: Long): Any = CacheKey(
        target = request.target,
        tag = request.query?.rawTag,
        literals = request.query?.literals,
        level = request.query?.level,
        packageName = request.query?.packageName,
        modificationCount = modificationCount,
    )

    private fun compute(request: SourceJumpRequest): SourceJumpResolution {
        request.target?.takeIf { it.isResolvable }?.let { target ->
            tier1(target)?.let { return SourceJumpResolution.Resolved(it, tier = 1) }
        }
        val query = request.query?.takeIf { !it.isEmpty } ?: return SourceJumpResolution.NotFound
        val ranked = tier2(query)
        if (ranked.isEmpty()) return SourceJumpResolution.NotFound
        return if (shouldPromptDisambiguation(ranked)) {
            SourceJumpResolution.Ambiguous(topTierSourceCandidates(ranked).take(MAX_CHOICES).map { it.candidate })
        } else {
            SourceJumpResolution.Resolved(ranked.first().candidate, tier = 2)
        }
    }

    // ---- Tier 1 ------------------------------------------------------------------------------

    private fun tier1(target: SourceJumpTarget): SourceCandidate? {
        val line = target.lineNumber
        fun candidate(ref: SourceFileRef) = SourceCandidate(ref.path, line, null, ref.declaredPackage)
        target.classFqn?.takeIf { it.isNotBlank() }?.let { fqn ->
            index.findByClassFqn(fqn).firstOrNull()?.let { return candidate(it) }
        }
        target.fileName?.takeIf { it.isNotBlank() }?.let { name ->
            bestFileMatch(index.findByFileName(name), target.classFqn)?.let { return candidate(it) }
        }
        target.shortClassName?.takeIf { it.isNotBlank() }?.let { short ->
            index.findByShortClassName(short).firstOrNull()?.let { return candidate(it) }
        }
        return null
    }

    private fun bestFileMatch(candidates: List<SourceFileRef>, classFqn: String?): SourceFileRef? {
        if (candidates.isEmpty()) return null
        if (candidates.size == 1 || classFqn.isNullOrBlank()) return candidates.first()
        val pkgPath = classFqn.substringBeforeLast('.', "").replace('.', '/')
        return candidates.firstOrNull { pkgPath.isNotEmpty() && it.path.replace('\\', '/').contains(pkgPath) }
            ?: candidates.first()
    }

    // ---- Tier 2 ------------------------------------------------------------------------------

    private fun tier2(query: SourceQuery): List<RankedSourceCandidate> {
        // 2a: files that look like the tag, plus files holding a "<tag>" string literal.
        val tagFiles = LinkedHashMap<String, SourceFileRef>()
        for (tag in query.tagCandidates) {
            for (ref in index.findByShortClassName(tag)) tagFiles.putIfAbsent(ref.path, ref)
            for (ext in SOURCE_EXTENSIONS) for (ref in index.findByFileName("$tag.$ext")) tagFiles.putIfAbsent(ref.path, ref)
            if (tagFiles.size >= MAX_TAG_FILES) break
        }
        val rawTag = query.rawTag
        if (rawTag != null && tagFiles.size < MAX_TAG_FILES) {
            for (hit in index.searchStringLiteral(rawTag, SEARCH_LIMIT)) tagFiles.putIfAbsent(hit.file.path, hit.file)
        }

        val candidates = ArrayList<SourceCandidate>()
        if (query.literals.isNotEmpty()) {
            for (file in tagFiles.values.take(MAX_TAG_FILES)) {
                val lines = index.readLines(file) ?: continue
                for ((i, text) in lines.withIndex()) {
                    if (query.literals.any { text.contains(it) }) {
                        candidates.add(SourceCandidate(file.path, i + 1, text.trim(), file.declaredPackage))
                    }
                }
            }
        }
        var ranked = rankSourceCandidates(query, candidates)
        if (ranked.firstOrNull()?.kind == SourceMatchKind.EXACT) return ranked

        // 2b: the stable literals searched directly (bounded hit count per literal).
        for (literal in query.literals) {
            for (hit in searchLiteral(literal)) {
                candidates.add(SourceCandidate(hit.file.path, hit.lineNumber, hit.lineText.trim(), hit.file.declaredPackage))
            }
        }
        ranked = rankSourceCandidates(query, candidates)
        if (ranked.firstOrNull()?.kind == SourceMatchKind.EXACT) return ranked

        // 2c: nothing quotes the message (it is dynamic): land on the tag's class / TAG constant.
        for (file in tagFiles.values.take(MAX_TAG_FILES)) {
            val lines = index.readLines(file)
            val tagLine = if (rawTag != null && lines != null) {
                lines.indexOfFirst { it.contains("\"$rawTag\"") }.takeIf { it >= 0 }
            } else {
                null
            }
            candidates.add(
                SourceCandidate(file.path, tagLine?.plus(1), tagLine?.let { lines?.get(it)?.trim() }, file.declaredPackage),
            )
        }
        return rankSourceCandidates(query, candidates)
    }

    /** Whole-fragment search first; when the index finds nothing, retry with its longest word. */
    private fun searchLiteral(literal: String): List<SourceLineHit> {
        val whole = index.searchStringLiteral(literal, SEARCH_LIMIT)
        if (whole.isNotEmpty()) return whole
        val word = LONGEST_WORD_REGEX.findAll(literal).map { it.value }.maxByOrNull { it.length } ?: return emptyList()
        if (word == literal || word.length < LogSourceQueryExtractor.MIN_LITERAL_LENGTH) return emptyList()
        return index.searchStringLiteral(word, SEARCH_LIMIT).filter { it.lineText.contains(literal) || literal.contains(word) }
    }

    companion object {
        const val CACHE_ENTRIES: Int = 200
        const val SEARCH_LIMIT: Int = 50
        const val MAX_TAG_FILES: Int = 12
        const val MAX_CHOICES: Int = 8
        private val SOURCE_EXTENSIONS = listOf("kt", "java")
        private val LONGEST_WORD_REGEX = Regex("[\\p{L}\\p{N}_]+")
    }
}

/** What the user is told / shown while a jump is resolved. */
sealed interface SourceJumpOutcome {
    /** Indexing is running: the jump continues once it finishes (honest notice, never "not found"). */
    data object WaitingForIndex : SourceJumpOutcome

    /** The file was opened. */
    data class Opened(val candidate: SourceCandidate) : SourceJumpOutcome

    /** Several equally plausible places: the Studio shows its candidate popover. */
    data class Ambiguous(val candidates: List<SourceCandidate>) : SourceJumpOutcome

    data class NotFound(val label: String) : SourceJumpOutcome
}

object SourceJumpMessages {
    const val WAITING_FOR_INDEX: String = "インデックス作成中のため完了後にソースを開きます…"

    fun notFound(label: String): String = "プロジェクト内に該当ソースが見つかりませんでした: $label"
}

/**
 * Runs work once the IDE is in smart mode. The IDE binding wraps a non-blocking read action;
 * tests drive it by hand to cover the indexing (dumb mode) path.
 */
interface SmartModeRunner {
    fun isDumb(): Boolean

    /** Runs [task] in smart mode off the UI thread and delivers its result to [onDone]; `null` on failure. */
    fun <T : Any> runWhenSmart(task: () -> T, onDone: (T?) -> Unit)
}

/**
 * Glues [SourceJumpPipeline] to a [SmartModeRunner]: emits [SourceJumpOutcome.WaitingForIndex] while
 * indexing, then the resolved outcome. Opening the chosen file is the caller's job.
 */
class SourceJumpEngine(
    index: SourceIndex,
    private val runner: SmartModeRunner,
    cacheEntries: Int = SourceJumpPipeline.CACHE_ENTRIES,
) {
    private val pipeline = SourceJumpPipeline(index, cacheEntries)

    val cacheSize: Int get() = pipeline.cacheSize

    fun jump(request: SourceJumpRequest, onOutcome: (SourceJumpOutcome) -> Unit) {
        if (!request.isResolvable) {
            onOutcome(SourceJumpOutcome.NotFound(request.label))
            return
        }
        if (runner.isDumb()) onOutcome(SourceJumpOutcome.WaitingForIndex)
        runner.runWhenSmart({ pipeline.resolve(request) }) { resolution ->
            onOutcome(
                when (resolution) {
                    is SourceJumpResolution.Resolved -> SourceJumpOutcome.Opened(resolution.candidate)
                    is SourceJumpResolution.Ambiguous -> SourceJumpOutcome.Ambiguous(resolution.candidates)
                    SourceJumpResolution.NotFound, null -> SourceJumpOutcome.NotFound(request.label)
                },
            )
        }
    }
}
