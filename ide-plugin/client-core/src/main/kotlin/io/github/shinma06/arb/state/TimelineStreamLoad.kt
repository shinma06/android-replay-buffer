package io.github.shinma06.arb.state

/**
 * Auxiliary Studio streams that load independently of the video viewport. A failed load is a
 * state of its own ([StreamLoadState.Failed]); it must never be shown as "0 events".
 */
enum class AuxStream(val label: String) {
    FILMSTRIP("フィルムストリップ"),
    DISCONTINUITIES("欠損・不連続"),
    CRASHES("クラッシュ"),
    SCREENS("画面遷移"),
}

sealed interface StreamLoadState {
    /** Not requested yet (initial state while the loader is running). */
    data object Pending : StreamLoadState

    /** Loaded; an empty list here really means "none recorded". */
    data object Loaded : StreamLoadState

    /** The request failed; the data is unknown, not empty. */
    data class Failed(val reason: String) : StreamLoadState
}

/** Normalises an exception into the short reason shown next to a failed stream. */
fun streamFailureReason(error: Throwable): String =
    error.message?.takeIf { it.isNotBlank() } ?: error::class.java.simpleName

/** One stream whose last load failed, as listed by the inline "取得できませんでした" banner. */
data class AuxStreamFailure(val stream: AuxStream, val reason: String)

/** Wording shared by the Studio banners (kept in client-core so tests assert the exact text). */
object StudioLoadMessages {
    /**
     * Calm inline progress while the remaining log pages stream in the background (no warning
     * colour: the Studio is already fully usable on the rows loaded so far).
     */
    fun logLoadProgress(loaded: Int, total: Int): String =
        "ログ読込中 ${formatCount(loaded)} / ${formatCount(total)} 行"

    /** Honest trust line shown next to the layer chips: rows shown out of every row of the bundle. */
    fun logShownOfTotal(shown: Int, total: Int): String =
        "表示 ${formatCount(shown)} / 全 ${formatCount(total)} 行"

    fun streamFailureNotice(failure: AuxStreamFailure): String =
        "${failure.stream.label}を取得できませんでした（${failure.reason}）。0 件ではなく未取得です。"

    fun editSaveFailureNotice(reason: String): String =
        "編集範囲（IN/OUT）の保存結果を確認できません（$reason）。再度開くと以前の範囲に戻る場合があります。"

    private fun formatCount(count: Int): String = String.format(java.util.Locale.ROOT, "%,d", count)
}
