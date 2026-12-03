package io.github.shinma06.arb.ui

import io.github.shinma06.arb.ide.ArbdDaemonService
import io.github.shinma06.arb.ipc.ArbdRpcClient
import org.junit.jupiter.api.Test
import java.io.IOException
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import kotlin.random.Random
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/**
 * Property and stress tests for UI frame mailbox coalescing and multi-view dispose isolation
 * (Hunter-1 §4.1 #13).
 *
 * Proves:
 * 1. `LatestValueMailbox` holds at most the single latest pending value across arbitrary
 *    offer/take sequences and schedules a drain iff the slot transitioned from empty to full.
 * 2. Under concurrent fast-producer / slow-consumer bursts, drained values are strictly
 *    monotonic, pending drain signals stay bounded, and the final offered frame is never lost.
 * 3. Disposing one or more views (`ArbToolWindowController`) sharing a single `ArbdDaemonService`
 *    never interrupts any in-flight shared IPC call and never prevents surviving views' in-flight
 *    or subsequent RPCs from completing cleanly.
 */
class ArbUiMailboxAndDisposePropertyTest {

    @Test
    fun mailboxOfferDrainMatchesSingleSlotLatestWinsOracle() {
        val rng = Random(20261203L)
        repeat(300) { trial ->
            val mailbox = LatestValueMailbox<Int>()
            var oraclePending: Int? = null
            var scheduledCount = 0
            var drainedCount = 0
            var nextSeq = 1
            val steps = 10 + rng.nextInt(70)

            repeat(steps) { step ->
                if (rng.nextInt(100) < 65) {
                    // Offer a new monotonic value
                    val value = nextSeq++
                    val shouldSchedule = mailbox.offer(value)
                    val expectedSchedule = (oraclePending == null)
                    assertEquals(
                        expectedSchedule,
                        shouldSchedule,
                        "trial $trial step $step: offer($value) schedule flag mismatch",
                    )
                    if (shouldSchedule) scheduledCount++
                    oraclePending = value
                } else {
                    // Drain
                    val got = mailbox.take()
                    assertEquals(
                        oraclePending,
                        got,
                        "trial $trial step $step: take() must return latest pending value",
                    )
                    if (got != null) drainedCount++
                    oraclePending = null
                }
                assertTrue(
                    scheduledCount <= drainedCount + 1,
                    "trial $trial step $step: pending drain count must never exceed 1",
                )
            }
            // Final drain matches oracle
            assertEquals(oraclePending, mailbox.take(), "trial $trial: final drain")
            assertEquals(null, mailbox.take(), "trial $trial: mailbox empty after final drain")
        }
    }

    @Test
    fun mailboxConcurrentBurstPreservesMonotonicityAndFinalFrame() {
        val mailbox = LatestValueMailbox<Int>()
        val consumerPool = Executors.newSingleThreadExecutor()
        try {
            repeat(20) { round ->
                val drained = CopyOnWriteArrayList<Int>()
                val scheduledDrains = AtomicInteger(0)
                val completedDrains = AtomicInteger(0)
                val totalFrames = 400
                val base = round * 10_000
                val lastValue = base + totalFrames

                for (i in 1..totalFrames) {
                    val value = base + i
                    if (mailbox.offer(value)) {
                        scheduledDrains.incrementAndGet()
                        consumerPool.execute {
                            // Slow EDT consumer simulation
                            Thread.yield()
                            mailbox.take()?.let(drained::add)
                            completedDrains.incrementAndGet()
                        }
                    }
                }
                // Wait for all scheduled consumer tasks to run on the single-threaded consumer.
                val flushLatch = CountDownLatch(1)
                consumerPool.execute {
                    mailbox.take()?.let(drained::add)
                    flushLatch.countDown()
                }
                assertTrue(flushLatch.await(5, TimeUnit.SECONDS), "round $round: consumer flush timed out")
                assertTrue(drained.isNotEmpty(), "round $round: at least one frame must drain")
                assertEquals(lastValue, drained.last(), "round $round: final frame must never be lost")
                assertEquals(null, mailbox.take(), "round $round: mailbox must be empty after flush")
                // Strictly monotonic: no older frame may ever appear after a newer frame.
                for (k in 1 until drained.size) {
                    assertTrue(
                        drained[k] > drained[k - 1],
                        "round $round: non-monotonic drain ${drained[k - 1]} -> ${drained[k]}",
                    )
                }
                assertTrue(
                    scheduledDrains.get() <= totalFrames,
                    "round $round: scheduled drains bounded",
                )
                assertEquals(
                    scheduledDrains.get(),
                    completedDrains.get(),
                    "round $round: every scheduled drain executed",
                )
            }
        } finally {
            consumerPool.shutdownNow()
        }
    }

    @Test
    fun disposingSubsetOfViewsNeverBreaksOtherViewsInFlightOrSubsequentRpcs() {
        val rng = Random(424242L)
        repeat(15) { round ->
            val viewCount = 4
            val holdGate = CountDownLatch(1)
            val entered = CountDownLatch(viewCount)
            val anyInterrupted = AtomicBoolean(false)
            val completedCalls = AtomicInteger(0)
            val postReleaseCalls = AtomicInteger(0)

            val sharedService = object : ArbdDaemonService() {
                override fun <T> withClient(block: (ArbdRpcClient) -> T): T {
                    if (holdGate.count > 0L) {
                        entered.countDown()
                        try {
                            holdGate.await(5, TimeUnit.SECONDS)
                        } catch (_: InterruptedException) {
                            anyInterrupted.set(true)
                            Thread.currentThread().interrupt()
                        }
                        completedCalls.incrementAndGet()
                    } else {
                        postReleaseCalls.incrementAndGet()
                    }
                    throw IOException("stub-complete")
                }
            }

            val views = List(viewCount) {
                ArbToolWindowController(
                    project = null,
                    daemonService = sharedService,
                    onOpenBundle = { _, _, _ -> },
                    pollIntervalMs = 0L,
                    screenshotDirResolver = { null },
                )
            }
            try {
                // Start an in-flight shared IPC call from every view simultaneously.
                views.forEach { it.refreshNow() }
                assertTrue(
                    entered.await(5, TimeUnit.SECONDS),
                    "round $round: all $viewCount views must enter shared withClient",
                )

                // Randomly dispose half the views while all shared IPC calls are still blocked.
                val order = (0 until viewCount).shuffled(rng)
                val disposedIdx = order.take(2).toSet()
                val survivorIdx = order.drop(2)
                for (idx in disposedIdx) {
                    views[idx].dispose()
                    assertTrue(views[idx].isWorkerShutdown, "round $round view $idx: worker shutdown")
                    // Post-dispose actions must drop silently (never throw RejectedExecutionException).
                    views[idx].refreshNow()
                    views[idx].captureScreenshot()
                }

                // Release the shared IPC gate: EVERY in-flight call must complete without interruption.
                holdGate.countDown()
                val waitDeadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5)
                while (completedCalls.get() < viewCount && System.nanoTime() < waitDeadline) {
                    Thread.sleep(10L)
                }
                assertEquals(
                    viewCount,
                    completedCalls.get(),
                    "round $round: all in-flight RPCs must complete even after peer view dispose",
                )
                assertFalse(
                    anyInterrupted.get(),
                    "round $round: disposing peer views must never interrupt shared IPC threads",
                )

                // Surviving views must still be able to run subsequent RPCs through the shared service.
                val expectedPostCalls = survivorIdx.size
                for (idx in survivorIdx) {
                    assertFalse(views[idx].isWorkerShutdown, "round $round survivor $idx still active")
                    views[idx].refreshNow()
                }
                val postDeadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5)
                while (postReleaseCalls.get() < expectedPostCalls && System.nanoTime() < postDeadline) {
                    Thread.sleep(10L)
                }
                assertEquals(
                    expectedPostCalls,
                    postReleaseCalls.get(),
                    "round $round: surviving views must complete subsequent RPCs cleanly",
                )
            } finally {
                holdGate.countDown()
                views.forEach { it.dispose() }
                sharedService.dispose()
            }
        }
    }
}
