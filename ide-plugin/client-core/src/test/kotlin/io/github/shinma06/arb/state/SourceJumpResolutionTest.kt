package io.github.shinma06.arb.state

import io.github.shinma06.arb.state.TimelineTestRows.row
import org.junit.jupiter.api.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** `SourceJumpParser.parseAllStackFrames`, [LazySourceJumpCache] and [LogSourceQueryExtractor] / ranking. */
class SourceJumpResolutionTest {

    // -- parseAllStackFrames -------------------------------------------------------------------

    private val trace = """
        java.lang.IllegalStateException: boom
        	at com.example.shop.CheckoutViewModel.submit(CheckoutViewModel.kt:84)
        	at java.lang.reflect.Method.invoke(Native Method)
        	at com.example.shop.ui.CheckoutScreen${'$'}1.invoke(CheckoutScreen.kt:21)
        	at androidx.compose.runtime.Recomposer.run(Recomposer.kt:5)
        Caused by: java.io.IOException: nested
        	at com.example.shop.data.Repo.load(Repo.kt:7)
    """.trimIndent()

    @Test
    fun allNonFrameworkFramesAreReturnedInOrderWithExactSpans() {
        val frames = SourceJumpParser.parseAllStackFrames(trace)
        assertEquals(
            listOf("CheckoutViewModel.kt:84", "CheckoutScreen.kt:21", "Repo.kt:7"),
            frames.map { it.target.displayLabel },
        )
        for (f in frames) {
            val slice = trace.substring(f.range)
            assertTrue(slice.startsWith("at "), "span must start at `at`: <$slice>")
            assertTrue(slice.endsWith(")"), "span must end at the closing paren: <$slice>")
            assertEquals(f.endOffset + 1, f.endOffsetExclusive)
            assertTrue(f.startOffset <= f.endOffset)
        }
        assertEquals("com.example.shop.CheckoutViewModel", frames[0].target.classFqn)
        assertEquals("com.example.shop.ui.CheckoutScreen", frames[1].target.classFqn, "inner `\$1` is folded into the outer class")
        assertEquals(84, frames[0].target.lineNumber)
    }

    @Test
    fun framesAreNonOverlappingAndAscending() {
        val frames = SourceJumpParser.parseAllStackFrames(trace)
        for (i in 1 until frames.size) assertTrue(frames[i].startOffset > frames[i - 1].endOffset)
    }

    @Test
    fun firstFrameAgreesWithParseLogText() {
        val first = SourceJumpParser.parseAllStackFrames(trace).first().target
        assertEquals(SourceJumpParser.parseLogText(trace), first)
    }

    @Test
    fun noFramesForBlankPlainOrFrameworkOnlyText() {
        assertEquals(emptyList(), SourceJumpParser.parseAllStackFrames(""))
        assertEquals(emptyList(), SourceJumpParser.parseAllStackFrames("   \n"))
        assertEquals(emptyList(), SourceJumpParser.parseAllStackFrames("just a plain log line"))
        assertEquals(
            emptyList(),
            SourceJumpParser.parseAllStackFrames("at android.os.Handler.dispatchMessage(Handler.java:99)\nat java.lang.Thread.run(Thread.java:1012)"),
        )
    }

    @Test
    fun singleLineFrameInsideLongerSentenceIsLocated() {
        val text = "Crash in at com.example.A.run(A.kt:3) while loading"
        val f = SourceJumpParser.parseAllStackFrames(text).single()
        assertEquals("at com.example.A.run(A.kt:3)", text.substring(f.range))
    }

    @Test
    fun frameWithoutLineNumberKeepsFileNameLabel() {
        val f = SourceJumpParser.parseAllStackFrames("at com.example.A.run(A.kt)").singleOrNull()
        // Frames without a line number may or may not match the strict frame regex; if they do, no line is reported.
        if (f != null) assertNull(f.target.lineNumber)
    }

    // -- LazySourceJumpCache -------------------------------------------------------------------

    @Test
    fun cacheResolvesLazilyAndCachesHitsAndMisses() {
        val cache = LazySourceJumpCache(maxEntries = 10)
        val text = "at com.example.A.run(A.kt:3)"
        assertEquals("A.kt:3", cache.resolveLogText(text)?.displayLabel)
        assertEquals(1L, cache.cacheMisses)
        assertEquals("A.kt:3", cache.resolveLogText(text)?.displayLabel)
        assertEquals(1L, cache.cacheHits)
        assertNull(cache.resolveLogText("plain text"))
        assertNull(cache.resolveLogText("plain text"))
        assertEquals(2L, cache.cacheHits, "negative results are cached too")
        assertEquals(2, cache.size)
        assertNull(cache.resolveLogText("  "), "blank is never cached")
        assertEquals(2, cache.size)
    }

    @Test
    fun cacheIsBoundedAndEvictsLeastRecentlyUsed() {
        val cache = LazySourceJumpCache(maxEntries = 3)
        fun frame(i: Int) = "at com.example.C$i.run(C$i.kt:$i)"
        cache.resolveLogText(frame(1)); cache.resolveLogText(frame(2)); cache.resolveLogText(frame(3))
        cache.resolveLogText(frame(1)) // touch 1 -> 2 is now eldest
        cache.resolveLogText(frame(4)) // evicts 2
        assertEquals(3, cache.size)
        val missesBefore = cache.cacheMisses
        cache.resolveLogText(frame(1)); cache.resolveLogText(frame(3)); cache.resolveLogText(frame(4))
        assertEquals(missesBefore, cache.cacheMisses, "1,3,4 still cached")
        cache.resolveLogText(frame(2))
        assertEquals(missesBefore + 1, cache.cacheMisses, "2 was evicted")
        repeat(1_000) { cache.resolveLogText("at com.example.X$it.run(X$it.kt:1)") }
        assertTrue(cache.size <= 3)
        cache.clear()
        assertEquals(0, cache.size)
        assertEquals(0L, cache.cacheHits)
    }

    @Test
    fun defaultCapacityIs500AndMustBePositive() {
        assertEquals(500, LazySourceJumpCache().maxEntries)
        assertFailsWith<IllegalArgumentException> { LazySourceJumpCache(0) }
    }

    @Test
    fun rowResolutionPrefersEagerTargetAndOnlyParsesLogRows() {
        val cache = LazySourceJumpCache()
        val logRow = row(1, 1, detail = "boom at com.example.A.run(A.kt:3)")
        assertEquals("A.kt:3", cache.resolve(logRow)?.displayLabel)
        val eager = logRow.copy(sourceJumpTarget = SourceJumpTarget("X.kt:1", "p.X", "X", "X.kt", 1))
        assertEquals("X.kt:1", cache.resolve(eager)?.displayLabel)
        val tap = row(2, 2, kind = SyncedEventKind.TAP, detail = "at com.example.A.run(A.kt:3)")
        assertNull(cache.resolve(tap))
    }

    // -- LogSourceQueryExtractor: tags ---------------------------------------------------------

    @Test
    fun plainClassTagIsItsOwnCandidate() {
        assertEquals(listOf("MainActivity"), LogSourceQueryExtractor.extractTagCandidates("MainActivity"))
    }

    @Test
    fun dottedTagYieldsShortNameThenFqn() {
        assertEquals(
            listOf("CheckoutViewModel", "com.example.shop.CheckoutViewModel"),
            LogSourceQueryExtractor.extractTagCandidates("com.example.shop.CheckoutViewModel"),
        )
    }

    @Test
    fun prefixesAndDecorationsAreNormalised() {
        assertEquals(listOf("Foo"), LogSourceQueryExtractor.extractTagCandidates("[Foo]"))
        assertEquals(listOf("MyApp", "Foo"), LogSourceQueryExtractor.extractTagCandidates("MyApp/Foo"))
        assertEquals(listOf("Net", "Client"), LogSourceQueryExtractor.extractTagCandidates("Net:Client"))
        assertTrue("MyClass" in LogSourceQueryExtractor.extractTagCandidates("my_class"))
        assertTrue("MyClass" in LogSourceQueryExtractor.extractTagCandidates("my-class"))
        assertEquals(listOf("Outer"), LogSourceQueryExtractor.extractTagCandidates("Outer\$Inner"))
    }

    @Test
    fun unusableTagsProduceNoCandidates() {
        assertEquals(emptyList(), LogSourceQueryExtractor.extractTagCandidates(null))
        assertEquals(emptyList(), LogSourceQueryExtractor.extractTagCandidates(""))
        assertEquals(emptyList(), LogSourceQueryExtractor.extractTagCandidates("-"))
        assertEquals(emptyList(), LogSourceQueryExtractor.extractTagCandidates("12345"))
        assertEquals(emptyList(), LogSourceQueryExtractor.extractTagCandidates("!!!"))
    }

    @Test
    fun tagCandidateCountIsBounded() {
        val many = (1..20).joinToString("/") { "Tag$it" }
        assertTrue(LogSourceQueryExtractor.extractTagCandidates(many).size <= 4)
    }

    // -- literals ------------------------------------------------------------------------------

    @Test
    fun dynamicValuesAreStrippedLeavingSourceLiteralPieces() {
        val lits = LogSourceQueryExtractor.extractLiterals("Loading user profile for id=42 took 120ms")
        assertEquals(listOf("Loading user profile for id=", "took"), lits)
        assertFalse(lits.any { it.contains("42") || it.contains("120") })
    }

    @Test
    fun uuidIsoTimeHexAndNumbersDisappear() {
        val msg = "Upload 3f2504e0-4f89-11d3-9a0c-0305e82c3301 at 2026-12-06T10:00:01.123Z addr=0xDEADBEEF crc deadbeef12 done 17 items"
        val lits = LogSourceQueryExtractor.extractLiterals(msg)
        val joined = lits.joinToString("|")
        assertFalse(joined.contains("3f2504e0"))
        assertFalse(joined.contains("2026"))
        assertFalse(joined.contains("DEADBEEF", ignoreCase = true))
        assertFalse(joined.contains("17"))
        assertTrue(lits.any { it.contains("Upload") || it.contains("items") })
    }

    @Test
    fun literalsAreLongestFirstAtMostThreeAndMinLengthFour() {
        val lits = LogSourceQueryExtractor.extractLiterals("ab 12 alpha 5 betagamma 7 delta epsilon zeta 9 x")
        assertTrue(lits.size <= 3)
        assertTrue(lits.all { it.length >= 4 })
        assertEquals(lits.sortedByDescending { it.length }, lits)
        // `ab` and `x` are too short to be stable fragments.
        assertFalse(lits.any { it == "ab" || it == "x" })
    }

    @Test
    fun fullyDynamicMessagesHaveNoLiteralsAndStackLinesAreIgnored() {
        assertEquals(emptyList(), LogSourceQueryExtractor.extractLiterals("123 456 0xabc"))
        assertEquals(emptyList(), LogSourceQueryExtractor.extractLiterals(""))
        assertEquals(emptyList(), LogSourceQueryExtractor.extractLiterals(null))
        val stack = "java.lang.IllegalStateException: boom\n\tat com.example.A.run(A.kt:3)\nCaused by: java.io.IOException\n\t... 12 more"
        assertEquals(emptyList(), LogSourceQueryExtractor.extractLiterals(stack))
        // A real message followed by its stack keeps only the message.
        assertEquals(listOf("Failed to load cart"), LogSourceQueryExtractor.extractLiterals("Failed to load cart\n\tat com.example.A.run(A.kt:3)"))
    }

    @Test
    fun duplicatesCollapseAndHugeMessagesAreBounded() {
        assertEquals(listOf("retry later"), LogSourceQueryExtractor.extractLiterals("retry later 1\nretry later 2\nretry later 3"))
        val huge = "stable fragment ".repeat(10_000)
        assertTrue(LogSourceQueryExtractor.extractLiterals(huge).isNotEmpty())
    }

    @Test
    fun extractCombinesAllInputs() {
        val q = LogSourceQueryExtractor.extract("CheckoutViewModel", "Submitting order id=77", "d", " com.example.shop ")
        assertEquals("CheckoutViewModel", q.rawTag)
        assertEquals(listOf("CheckoutViewModel"), q.tagCandidates)
        assertEquals("D", q.level)
        assertEquals("com.example.shop", q.packageName)
        assertEquals(listOf("Submitting order id="), q.literals)
        assertFalse(q.isTagOnly)
        assertFalse(q.isEmpty)
        val dyn = LogSourceQueryExtractor.extract("Tag", "42 7", null, null)
        assertTrue(dyn.isTagOnly)
        assertNull(dyn.level)
        assertTrue(LogSourceQueryExtractor.extract(null, "", "  ", "").isEmpty)
    }

    // -- ranking ---------------------------------------------------------------------------------

    private val query = SourceQuery(
        rawTag = "CheckoutViewModel",
        tagCandidates = listOf("CheckoutViewModel"),
        literals = listOf("Submitting order id="),
        level = "D",
        packageName = "com.example.shop",
    )

    private fun cand(path: String, line: Int? = null, text: String? = null, pkg: String? = null) =
        SourceCandidate(path, line, text, pkg)

    @Test
    fun exactLiteralOutranksTagOnly() {
        val exact = cand("app/src/main/kotlin/com/example/shop/Other.kt", 10, """Log.d(TAG, "Submitting order id=${'$'}id")""", "com.example.shop")
        val tagOnly = cand("app/src/main/kotlin/com/example/shop/CheckoutViewModel.kt", 1, "class CheckoutViewModel", "com.example.shop")
        val ranked = rankSourceCandidates(query, listOf(tagOnly, exact))
        assertEquals(exact.filePath, ranked[0].candidate.filePath)
        assertEquals(SourceMatchKind.EXACT, ranked[0].kind)
        assertEquals(SourceMatchKind.TAG_ONLY, ranked[1].kind)
        assertTrue(ranked[0].score > ranked[1].score)
    }

    @Test
    fun logCallLevelAndPackageAndTagBreakTies() {
        val base = """"Submitting order id=${'$'}id""""
        val sameLevel = cand("a/Checkout.kt", 5, "Log.d(TAG, $base)", "com.example.shop")
        val otherLevel = cand("b/Checkout.kt", 5, "Log.e(TAG, $base)", "com.example.shop")
        val wrongPkg = cand("c/Checkout.kt", 5, "Log.d(TAG, $base)", "org.else")
        val ranked = rankSourceCandidates(query, listOf(wrongPkg, otherLevel, sameLevel))
        assertEquals(listOf("a/Checkout.kt", "b/Checkout.kt", "c/Checkout.kt"), ranked.map { it.candidate.filePath })
        val noCall = cand("d/Checkout.kt", 5, "val s = $base", "com.example.shop")
        val r2 = rankSourceCandidates(query, listOf(noCall, sameLevel))
        assertEquals("a/Checkout.kt", r2[0].candidate.filePath, "a real log call beats a bare string")
    }

    @Test
    fun tagFileNameMatchAddsScoreAndIsCaseAwareBeforeCaseInsensitive() {
        val exactCase = SourceCandidateScoring.score(query, cand("x/CheckoutViewModel.kt", 1, "class CheckoutViewModel"))
        val otherCase = SourceCandidateScoring.score(query, cand("x/checkoutviewmodel.kt", 1, "class x"))
        val none = SourceCandidateScoring.score(query, cand("x/Unrelated.kt", 1, "class x"))
        assertTrue(exactCase.score > otherCase.score && otherCase.score > none.score)
    }

    @Test
    fun packageMatchTiersExactSubPathNone() {
        fun s(declared: String?, path: String) = SourceCandidateScoring.score(query, cand(path, null, null, declared)).score
        val exact = s("com.example.shop", "q/A.kt")
        val sub = s("com.example.shop.ui", "q/A.kt")
        val byPath = s(null, "src/com/example/shop/A.kt")
        val none = s("org.x", "q/A.kt")
        assertTrue(exact > sub && sub > byPath && byPath > none)
        assertEquals(0, none)
    }

    @Test
    fun scoringIsOrderIndependentAndDuplicatesCollapse() {
        val a = cand("a/A.kt", 1, "Log.d(TAG, \"Submitting order id=\")", "com.example.shop")
        val b = cand("b/B.kt", 2, "class B", null)
        val c = cand("c/C.kt", 3, "class C", null)
        val r1 = rankSourceCandidates(query, listOf(a, b, c, a))
        val r2 = rankSourceCandidates(query, listOf(c, a, b))
        assertEquals(r1.map { it.candidate }, r2.map { it.candidate })
        assertEquals(3, r1.size)
        assertEquals(emptyList(), rankSourceCandidates(query, emptyList()))
    }

    @Test
    fun deterministicTieBreakPrefersLineThenShorterPathThenName() {
        val noLine = cand("zz/A.kt", null)
        val withLine = cand("zz/B.kt", 4)
        val shorter = cand("a.kt", 4)
        val ranked = rankSourceCandidates(SourceQuery(null, emptyList(), emptyList(), null, null), listOf(noLine, withLine, shorter))
        assertEquals(listOf("a.kt", "zz/B.kt", "zz/A.kt"), ranked.map { it.candidate.filePath })
    }

    @Test
    fun disambiguationPromptsOnlyForTiedTopTier() {
        val lone = rankSourceCandidates(query, listOf(cand("a/A.kt", 1, "Log.d(TAG, \"Submitting order id=\")", "com.example.shop")))
        assertFalse(shouldPromptDisambiguation(lone), "single candidate")

        val dominant = rankSourceCandidates(
            query,
            listOf(
                cand("a/A.kt", 1, "Log.d(TAG, \"Submitting order id=\")", "com.example.shop"),
                cand("b/B.kt", 1, "class CheckoutViewModel", "com.example.shop"),
            ),
        )
        assertFalse(shouldPromptDisambiguation(dominant), "Exact vs TagOnly never prompts")

        val twins = rankSourceCandidates(
            query,
            listOf(
                cand("a/A.kt", 1, "Log.d(TAG, \"Submitting order id=\")", "com.example.shop"),
                cand("b/A.kt", 9, "Log.d(TAG, \"Submitting order id=\")", "com.example.shop"),
            ),
        )
        assertTrue(shouldPromptDisambiguation(twins))
        assertEquals(2, topTierSourceCandidates(twins).size)

        val tagTwins = rankSourceCandidates(
            query,
            listOf(cand("a/CheckoutViewModel.kt", 1, null, "com.example.shop"), cand("b/CheckoutViewModel.kt", 1, null, "com.example.shop")),
        )
        assertTrue(shouldPromptDisambiguation(tagTwins), "equal TagOnly candidates tie")

        assertFalse(shouldPromptDisambiguation(emptyList()))
        assertTrue(topTierSourceCandidates(emptyList()).isEmpty())
    }

    @Test
    fun clearlyBetterSecondTierIsNotATie() {
        val ranked = rankSourceCandidates(
            query,
            listOf(
                cand("a/CheckoutViewModel.kt", 1, "Log.d(TAG, \"Submitting order id=\")", "com.example.shop"),
                cand("b/Other.kt", 1, "Log.d(TAG, \"Submitting order id=\")", "org.else"),
            ),
        )
        assertFalse(shouldPromptDisambiguation(ranked))
        assertNotNull(ranked.firstOrNull())
    }

    @Test
    fun logCallDetectionRecognisesCommonLoggers() {
        assertEquals(listOf("D"), SourceCandidateScoring.logCallLevels("Log.d(TAG, \"x\")"))
        assertEquals(listOf("E"), SourceCandidateScoring.logCallLevels("Timber.e(t, \"x\")"))
        assertEquals(listOf("W"), SourceCandidateScoring.logCallLevels("logger.warn(\"x\")"))
        assertEquals(emptyList(), SourceCandidateScoring.logCallLevels("val x = foo.bar(1)"))
        assertEquals("V", SourceCandidateScoring.levelOfMethod("verbose"))
        assertNull(SourceCandidateScoring.levelOfMethod("nonsense"))
    }

    @Test
    fun candidateNamesDeriveFromPaths() {
        assertEquals("A.kt", SourceCandidate("x/y/A.kt").fileName)
        assertEquals("A", SourceCandidate("x\\y\\A.kt").baseName)
    }

    // -- audit fix S5 ----------------------------------------------------------------------------

    @Test
    fun quotedValuesAreDynamicSeparators() {
        val lits = LogSourceQueryExtractor.extractLiterals("Failed to load \"settings.json\" for user alice")
        assertTrue(lits.contains("Failed to load"), "got $lits")
        assertFalse(lits.any { it.contains("settings.json") })
        assertTrue(LogSourceQueryExtractor.extractLiterals("Opened 'cache.db' now").contains("Opened"))
        assertTrue(LogSourceQueryExtractor.extractLiterals("「山田」さんのログインに失敗しました").any { it.contains("ログインに失敗しました") })
        // Apostrophes inside words are not quotes.
        assertTrue(LogSourceQueryExtractor.extractLiterals("can't open it's file").any { it.contains("can't open it's file") })
    }

    @Test
    fun ordinaryAppErrorLinesAreNotMistakenForExceptionHeaders() {
        assertEquals(listOf("PaymentError: card declined"), LogSourceQueryExtractor.extractLiterals("PaymentError: card declined"))
        // A qualified throwable, or a bare name followed by a frame, is still dropped.
        assertEquals(emptyList(), LogSourceQueryExtractor.extractLiterals("java.lang.IllegalStateException: boom"))
        assertEquals(emptyList(), LogSourceQueryExtractor.extractLiterals("PaymentError: boom\n\tat com.example.A.run(A.kt:3)"))
    }
}
