package io.github.shinma06.arb.ide

import com.android.tools.idea.projectsystem.ProjectApplicationIdsProvider
import com.intellij.openapi.progress.ProcessCanceledException
import com.intellij.openapi.project.Project

/**
 * [AndroidTargetAppProvider] backed by the Android plugin's `ProjectApplicationIdsProvider`.
 *
 * Only this class touches Android plugin API, and it is registered as a project service solely by
 * `META-INF/arb-android.xml` (an optional dependency), so it is never loaded without the Android plugin.
 * Any linkage problem (the API moved in a newer Studio) degrades to "unknown" instead of failing.
 */
class AndroidPluginTargetAppProvider(private val project: Project) : AndroidTargetAppProvider {
    override fun projectApplicationIds(): Set<String> {
        if (project.isDisposed) return emptySet()
        return try {
            ProjectApplicationIdsProvider.getInstance(project).getPackageNames().toSet()
        } catch (e: ProcessCanceledException) {
            throw e
        } catch (_: LinkageError) {
            emptySet()
        } catch (_: RuntimeException) {
            emptySet()
        }
    }
}
