package io.github.shinma06.arb.state

import org.junit.jupiter.api.Test
import kotlin.test.assertEquals
import kotlin.test.assertIs
import kotlin.test.assertNull
import kotlin.test.assertTrue

class SourceJumpPipelineTest {
    private class FakeIndex(
        private val files: Map<String, String>,
        var modCount: Long = 1L,
        val dumb: Boolean = false,
    ) : SourceIndex {
        var searches = 0

        private fun ref(path: String) = SourceFileRef(path, files.getValue(path).lineSequence().firstOrNull { it.startsWith("package ") }?.removePrefix("package ")?.trim())

        override fun modificationCount(): Long = modCount
        override fun findByClassFqn(fqn: String) = files.keys.filter { path ->
            val pkg = fqn.substringBeforeLast('.', "").replace('.', '/')
            path.endsWith("/" + fqn.substringAfterLast('.') + ".kt") && path.contains(pkg)
        }.map(::ref)
        override fun findByFileName(fileName: String) = files.keys.filter { it.substringAfterLast('/') == fileName }.map(::ref)
        override fun findByShortClassName(shortName: String) = findByFileName("$shortName.kt") + findByFileName("$shortName.java")
        override fun searchStringLiteral(word: String, limit: Int): List<SourceLineHit> {
            searches++
            val out = ArrayList<SourceLineHit>()
            for ((path, text) in files) {
                for ((i, line) in text.lines().withIndex()) {
                    if (line.contains("\"") && line.contains(word) && out.size < limit) out.add(SourceLineHit(ref(path), i + 1, line))
                }
            }
            return out
        }
        override fun readLines(file: SourceFileRef): List<String>? = files[file.path]?.lines()
    }

    private val login = """
        package com.example.app.ui
        class LoginViewModel {
            private val TAG = "LoginViewModel"
            fun submit() {
                Log.d(TAG, "Submitting credentials for user=${'$'}name")
                Log.e(TAG, "Login failed unexpectedly")
            }
        }
    """.trimIndent()

    private val other = """
        package com.example.app.data
        class AuthRepository {
            fun refresh() { Log.i("AuthRepository", "Token refreshed") }
        }
    """.trimIndent()

    private fun index(vararg files: Pair<String, String>, modCount: Long = 1L) = FakeIndex(files.toMap(), modCount)

    private fun query(tag: String?, message: String, level: String = "D", pkg: String? = "com.example.app") =
        LogSourceQueryExtractor.extract(tag, message, level, pkg)

    @Test
    fun tier1ResolvesStackFramesByFqnWithTheFrameLine() {
        val pipeline = SourceJumpPipeline(index("/p/com/example/app/ui/LoginViewModel.kt" to login))
        val target = SourceJumpParser.parseLogText("at com.example.app.ui.LoginViewModel.submit(LoginViewModel.kt:42)")!!
        val r = assertIs<SourceJumpResolution.Resolved>(pipeline.resolve(SourceJumpRequest(target = target)))
        assertEquals(1, r.tier)
        assertEquals(42, r.candidate.lineNumber)
        assertTrue(r.candidate.filePath.endsWith("LoginViewModel.kt"))
    }

    @Test
    fun tier1FallsBackToFileNameThenShortClassName() {
        val pipeline = SourceJumpPipeline(index("/p/a/b/MainActivity.kt" to "package a.b", "/p/c/MainActivity.kt" to "package c"))
        val byFile = SourceJumpTarget("MainActivity.kt:7", classFqn = "x.y.MainActivity", fileName = "MainActivity.kt", lineNumber = 7)
        assertIs<SourceJumpResolution.Resolved>(pipeline.resolve(SourceJumpRequest(target = byFile)))
        val byShort = SourceJumpTarget("MainActivity", shortClassName = "MainActivity")
        assertIs<SourceJumpResolution.Resolved>(pipeline.resolve(SourceJumpRequest(target = byShort)))
    }

    @Test
    fun tier2aFindsTheExactOutputLineInTheTagFile() {
        val pipeline = SourceJumpPipeline(index("/p/com/example/app/ui/LoginViewModel.kt" to login, "/p/com/example/app/data/AuthRepository.kt" to other))
        val q = query("LoginViewModel", "Submitting credentials for user=alice")
        val r = assertIs<SourceJumpResolution.Resolved>(pipeline.resolve(SourceJumpRequest(query = q)))
        assertEquals(2, r.tier)
        assertEquals(5, r.candidate.lineNumber, "the Log.d line, not the class or the TAG constant")
    }

    @Test
    fun tier2bFindsTheLiteralWhenTheTagMatchesNoFile() {
        val pipeline = SourceJumpPipeline(index("/p/com/example/app/data/AuthRepository.kt" to other, "/p/com/example/app/ui/LoginViewModel.kt" to login))
        val q = query("AppTag", "Token refreshed")
        val r = assertIs<SourceJumpResolution.Resolved>(pipeline.resolve(SourceJumpRequest(query = q)))
        assertTrue(r.candidate.filePath.endsWith("AuthRepository.kt"))
        assertEquals(3, r.candidate.lineNumber)
    }

    @Test
    fun tier2cLandsOnTheTagConstantWhenTheMessageIsFullyDynamic() {
        val pipeline = SourceJumpPipeline(index("/p/com/example/app/ui/LoginViewModel.kt" to login))
        val q = query("LoginViewModel", "12345")
        assertTrue(q.isTagOnly)
        val r = assertIs<SourceJumpResolution.Resolved>(pipeline.resolve(SourceJumpRequest(query = q)))
        assertEquals(3, r.candidate.lineNumber, "the TAG constant line")
    }

    @Test
    fun equallyPlausibleFilesAreOfferedAsChoices() {
        val a = "package app.one\nclass Sync { val TAG = \"Sync\" }"
        val b = "package app.two\nclass Sync { val TAG = \"Sync\" }"
        val pipeline = SourceJumpPipeline(index("/m1/Sync.kt" to a, "/m2/Sync.kt" to b))
        val r = assertIs<SourceJumpResolution.Ambiguous>(pipeline.resolve(SourceJumpRequest(query = query("Sync", "1 2 3", pkg = null))))
        assertEquals(2, r.candidates.size)
    }

    @Test
    fun nothingFoundIsNotFound() {
        val pipeline = SourceJumpPipeline(index("/p/Other.kt" to "package x"))
        assertEquals(SourceJumpResolution.NotFound, pipeline.resolve(SourceJumpRequest(query = query("Missing", "Unseen words here"))))
        assertEquals(SourceJumpResolution.NotFound, pipeline.resolve(SourceJumpRequest()))
    }

    @Test
    fun resultsAreCachedUntilTheCodeChanges() {
        val idx = index("/p/com/example/app/data/AuthRepository.kt" to other)
        val pipeline = SourceJumpPipeline(idx)
        val q = query("AppTag", "Token refreshed")
        pipeline.resolve(SourceJumpRequest(query = q))
        val afterFirst = idx.searches
        assertTrue(afterFirst > 0)
        pipeline.resolve(SourceJumpRequest(query = q))
        assertEquals(afterFirst, idx.searches, "second identical request served from the cache")
        idx.modCount++
        pipeline.resolve(SourceJumpRequest(query = q))
        assertTrue(idx.searches > afterFirst, "a code edit invalidates the cache")
    }

    @Test
    fun cacheIsBoundedToTwoHundredEntries() {
        val cache = BoundedLruCache<Int, Int>(SourceJumpPipeline.CACHE_ENTRIES)
        for (i in 0 until 500) cache[i] = i
        assertEquals(200, cache.size)
        assertNull(cache[0])
        assertEquals(499, cache[499])
    }

    private class ManualRunner(var dumb: Boolean) : SmartModeRunner {
        var pending: (() -> Unit)? = null
        override fun isDumb(): Boolean = dumb
        override fun <T : Any> runWhenSmart(task: () -> T, onDone: (T?) -> Unit) {
            val run = { onDone(task()) }
            if (dumb) pending = run else run()
        }
        fun finishIndexing() {
            dumb = false
            pending?.invoke()
            pending = null
        }
    }

    @Test
    fun dumbModeAnnouncesWaitingThenOpensAfterIndexingInsteadOfReportingNotFound() {
        val runner = ManualRunner(dumb = true)
        val engine = SourceJumpEngine(index("/p/com/example/app/ui/LoginViewModel.kt" to login), runner)
        val outcomes = ArrayList<SourceJumpOutcome>()
        engine.jump(SourceJumpRequest(query = query("LoginViewModel", "Login failed unexpectedly")), outcomes::add)
        assertEquals(listOf<SourceJumpOutcome>(SourceJumpOutcome.WaitingForIndex), outcomes)
        runner.finishIndexing()
        assertEquals(2, outcomes.size)
        assertIs<SourceJumpOutcome.Opened>(outcomes[1])
        assertEquals("インデックス作成中のため完了後にソースを開きます…", SourceJumpMessages.WAITING_FOR_INDEX)
    }

    @Test
    fun smartModeSkipsTheWaitingNoticeAndUnresolvableRequestsAreNotFound() {
        val engine = SourceJumpEngine(index("/p/Other.kt" to "package x"), ManualRunner(dumb = false))
        val outcomes = ArrayList<SourceJumpOutcome>()
        engine.jump(SourceJumpRequest(), outcomes::add)
        engine.jump(SourceJumpRequest(query = query("Nope", "Nothing matches this text")), outcomes::add)
        assertEquals(2, outcomes.size)
        assertTrue(outcomes.all { it is SourceJumpOutcome.NotFound })
    }
}
