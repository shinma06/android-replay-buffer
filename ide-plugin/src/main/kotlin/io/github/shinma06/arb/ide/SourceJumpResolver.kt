package io.github.shinma06.arb.ide

import com.intellij.openapi.Disposable
import com.intellij.openapi.application.ApplicationManager
import com.intellij.openapi.application.ModalityState
import com.intellij.openapi.application.ReadAction
import com.intellij.openapi.diagnostic.Logger
import com.intellij.openapi.fileEditor.FileDocumentManager
import com.intellij.openapi.fileEditor.OpenFileDescriptor
import com.intellij.openapi.progress.ProcessCanceledException
import com.intellij.openapi.project.DumbService
import com.intellij.openapi.project.Project
import com.intellij.openapi.util.Disposer
import com.intellij.openapi.util.TextRange
import com.intellij.openapi.vfs.LocalFileSystem
import com.intellij.openapi.vfs.VirtualFile
import com.intellij.psi.JavaPsiFacade
import com.intellij.psi.search.FilenameIndex
import com.intellij.psi.search.GlobalSearchScope
import com.intellij.psi.search.PsiShortNamesCache
import com.intellij.psi.search.PsiSearchHelper
import com.intellij.psi.search.UsageSearchContext
import com.intellij.psi.util.PsiModificationTracker
import com.intellij.util.concurrency.AppExecutorUtil
import io.github.shinma06.arb.state.SmartModeRunner
import io.github.shinma06.arb.state.SourceCandidate
import io.github.shinma06.arb.state.SourceFileRef
import io.github.shinma06.arb.state.SourceIndex
import io.github.shinma06.arb.state.SourceJumpEngine
import io.github.shinma06.arb.state.SourceJumpOutcome
import io.github.shinma06.arb.state.SourceJumpRequest
import io.github.shinma06.arb.state.SourceLineHit
import java.util.concurrent.Callable
import java.util.function.Consumer

/**
 * PC-side IDE source navigation from log rows: stack frames, `File.kt:NN`, crash classes, screens
 * (Tier 1) and plain app log lines (Tier 2). Purely PC-side (zero device load) and cleanly testable:
 * the resolution rules live in client-core's `SourceJumpPipeline`; this seam only decides *where* the
 * answer is delivered.
 */
interface SourceJumpResolver {
    /**
     * Resolves [request] without blocking the caller and reports every step to [onOutcome]
     * (`WaitingForIndex` while indexing, then `Opened` / `Ambiguous` / `NotFound`).
     */
    fun resolve(request: SourceJumpRequest, onOutcome: (SourceJumpOutcome) -> Unit)

    /** Opens one candidate the user picked from an `Ambiguous` outcome. Returns `true` when it was opened. */
    fun open(candidate: SourceCandidate): Boolean = false
}

/**
 * Production Android Studio / IntelliJ Platform [SourceJumpResolver].
 *
 * Every search runs in `ReadAction.nonBlocking(...).inSmartMode(project)`, so the EDT is never
 * blocked and an indexing run delays the jump instead of reporting "not found". The latest jump of
 * this resolver replaces an unfinished earlier one (`coalesceBy`), and everything expires with it.
 */
class IntelliJSourceJumpResolver(
    private val project: Project,
) : SourceJumpResolver, Disposable {
    private val logger = Logger.getInstance(IntelliJSourceJumpResolver::class.java)
    private val index = IntelliJSourceIndex(project)
    private val engine = SourceJumpEngine(index, IntelliJSmartModeRunner(project, this))

    init {
        Disposer.register(project, this)
    }

    override fun resolve(request: SourceJumpRequest, onOutcome: (SourceJumpOutcome) -> Unit) {
        if (project.isDisposed) {
            onOutcome(SourceJumpOutcome.NotFound(request.label))
            return
        }
        engine.jump(request) { outcome ->
            if (outcome is SourceJumpOutcome.Opened && !navigate(outcome.candidate)) {
                onOutcome(SourceJumpOutcome.NotFound(request.label))
            } else {
                onOutcome(outcome)
            }
        }
    }

    override fun open(candidate: SourceCandidate): Boolean = navigate(candidate)

    /** Opens [candidate] at its line on the EDT (the caller is already there when called from a finished smart read). */
    private fun navigate(candidate: SourceCandidate): Boolean {
        val vf = index.virtualFileOf(candidate.filePath)?.takeIf { it.isValid } ?: return false
        val zeroBasedLine = ((candidate.lineNumber ?: 1) - 1).coerceAtLeast(0)
        val openTask = Runnable {
            if (!project.isDisposed && vf.isValid) {
                OpenFileDescriptor(project, vf, zeroBasedLine, 0).navigate(true)
            }
        }
        val app = ApplicationManager.getApplication()
        if (app.isDispatchThread) {
            openTask.run()
        } else {
            app.invokeLater(openTask)
        }
        logger.debug("ARB source jump opened ${candidate.filePath}:${candidate.lineNumber}")
        return true
    }

    override fun dispose() = Unit
}

/** Non-blocking, smart-mode-only read action runner (never the deprecated blocking variants). */
private class IntelliJSmartModeRunner(
    private val project: Project,
    private val parent: Disposable,
) : SmartModeRunner {
    private val logger = Logger.getInstance(IntelliJSmartModeRunner::class.java)

    override fun isDumb(): Boolean = DumbService.isDumb(project)

    override fun <T : Any> runWhenSmart(task: () -> T, onDone: (T?) -> Unit) {
        ReadAction.nonBlocking(
            Callable<T?> {
                try {
                    task()
                } catch (e: ProcessCanceledException) {
                    throw e
                } catch (e: RuntimeException) {
                    logger.debug("ARB PSI source jump failed", e)
                    null
                } catch (e: LinkageError) {
                    logger.debug("ARB PSI source jump unavailable", e)
                    null
                }
            },
        )
            .inSmartMode(project)
            .expireWith(parent)
            .coalesceBy(parent)
            .finishOnUiThread(ModalityState.nonModal(), Consumer<T?> { onDone(it) })
            .submit(AppExecutorUtil.getAppExecutorService())
    }
}

/** [SourceIndex] over the IDE's PSI indexes. Every method is called inside a smart-mode read action. */
private class IntelliJSourceIndex(private val project: Project) : SourceIndex {
    private val known = object : LinkedHashMap<String, VirtualFile>(64, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, VirtualFile>?): Boolean = size > MAX_KNOWN_FILES
    }

    fun virtualFileOf(path: String): VirtualFile? =
        synchronized(known) { known[path] } ?: LocalFileSystem.getInstance().findFileByPath(path)

    override fun modificationCount(): Long = PsiModificationTracker.getInstance(project).modificationCount

    private fun ref(vf: VirtualFile): SourceFileRef {
        synchronized(known) { known[vf.path] = vf }
        return SourceFileRef(vf.path, declaredPackage(vf))
    }

    private fun declaredPackage(vf: VirtualFile): String? {
        val text = headOf(vf) ?: return null
        return PACKAGE_REGEX.find(text)?.groupValues?.get(1)
    }

    private fun headOf(vf: VirtualFile): CharSequence? {
        if (!vf.isValid || vf.isDirectory) return null
        FileDocumentManager.getInstance().getCachedDocument(vf)?.let { return it.charsSequence.take(HEAD_CHARS) }
        if (vf.length > MAX_READ_BYTES) return null
        return try {
            String(vf.contentsToByteArray(), vf.charset).take(HEAD_CHARS)
        } catch (_: java.io.IOException) {
            null
        }
    }

    override fun findByClassFqn(fqn: String): List<SourceFileRef> = try {
        val facade = JavaPsiFacade.getInstance(project)
        val projectScope = GlobalSearchScope.projectScope(project)
        val psiClass = facade.findClass(fqn, projectScope) ?: facade.findClass(fqn, GlobalSearchScope.allScope(project))
        listOfNotNull(psiClass?.navigationElement?.containingFile?.virtualFile?.let(::ref))
    } catch (_: LinkageError) {
        emptyList()
    }

    override fun findByFileName(fileName: String): List<SourceFileRef> =
        FilenameIndex.getVirtualFilesByName(fileName, GlobalSearchScope.projectScope(project)).map(::ref)

    override fun findByShortClassName(shortName: String): List<SourceFileRef> = try {
        PsiShortNamesCache.getInstance(project)
            .getClassesByName(shortName, GlobalSearchScope.projectScope(project))
            .mapNotNull { it.navigationElement?.containingFile?.virtualFile }
            .distinctBy { it.path }
            .map(::ref)
    } catch (_: LinkageError) {
        emptyList()
    }

    override fun searchStringLiteral(word: String, limit: Int): List<SourceLineHit> {
        if (word.isBlank() || limit <= 0) return emptyList()
        val hits = ArrayList<SourceLineHit>(minOf(limit, 16))
        val seen = HashSet<Pair<String, Int>>()
        val processor = com.intellij.psi.search.TextOccurenceProcessor { element, offsetInElement ->
            val file = element.containingFile ?: return@TextOccurenceProcessor true
            val vf = file.virtualFile ?: return@TextOccurenceProcessor true
            val document = file.viewProvider.document ?: return@TextOccurenceProcessor true
            val offset = (element.textRange.startOffset + offsetInElement).coerceIn(0, document.textLength)
            val line = document.getLineNumber(offset)
            if (seen.add(vf.path to line)) {
                val text = document.getText(TextRange(document.getLineStartOffset(line), document.getLineEndOffset(line)))
                hits.add(SourceLineHit(ref(vf), line + 1, text))
            }
            hits.size < limit
        }
        PsiSearchHelper.getInstance(project).processElementsWithWord(
            processor,
            GlobalSearchScope.projectScope(project),
            word,
            UsageSearchContext.IN_STRINGS,
            true,
        )
        return hits
    }

    override fun readLines(file: SourceFileRef): List<String>? {
        val vf = virtualFileOf(file.path)?.takeIf { it.isValid && !it.isDirectory } ?: return null
        FileDocumentManager.getInstance().getCachedDocument(vf)?.let { return it.charsSequence.toString().lines() }
        if (vf.length > MAX_READ_BYTES) return null
        return try {
            String(vf.contentsToByteArray(), vf.charset).lines()
        } catch (_: java.io.IOException) {
            null
        }
    }

    private companion object {
        const val MAX_KNOWN_FILES: Int = 2_000
        const val MAX_READ_BYTES: Long = 2L * 1024 * 1024
        const val HEAD_CHARS: Int = 4_096
        val PACKAGE_REGEX = Regex("""(?m)^\s*package\s+([\w.]+)""")
    }
}
