package io.github.shinma06.arb.ide

import com.intellij.openapi.project.Project

/**
 * The applicationIds of the project open in the IDE: the "app under development" the Studio log
 * timeline keeps in front (design 28 §1.3). The Android-aware implementation lives in
 * [AndroidPluginTargetAppProvider] and is registered only by `arb-android.xml`, so IDEs without the
 * Android plugin fall back to the no-op provider and the Studio infers the app from the bundle alone.
 */
interface AndroidTargetAppProvider {
    /** applicationIds of the open project, empty when unknown. Safe to call off the EDT; never throws. */
    fun projectApplicationIds(): Set<String>

    companion object {
        /** The project's provider, or [NoOp] when there is no project or the Android plugin is absent. */
        fun forProject(project: Project?): AndroidTargetAppProvider {
            if (project == null || project.isDisposed) return NoOp
            return runCatching { project.getService(AndroidTargetAppProvider::class.java) }.getOrNull() ?: NoOp
        }
    }

    /** Default when no Android project system is available. */
    object NoOp : AndroidTargetAppProvider {
        override fun projectApplicationIds(): Set<String> = emptySet()
    }
}
