package io.github.shinma06.arb.state

/**
 * Lightweight per-bundle string interner. Log rows repeat a tiny vocabulary (`tag`, `level`,
 * `packageName`) hundreds of thousands of times; sharing one instance per distinct value keeps
 * the 200k-row model compact without a global (leaky) `String.intern()`.
 *
 * Not thread-safe: create one pool per build call (or per bundle on a single builder thread).
 * Growth is bounded by [maxEntries]; beyond the cap values are returned unchanged so a
 * pathological bundle (every tag unique) can never turn the pool into a second copy of the data.
 */
class StringPool(private val maxEntries: Int = DEFAULT_MAX_ENTRIES) {
    init {
        require(maxEntries >= 1) { "maxEntries must be >= 1, got $maxEntries" }
    }

    private val table = HashMap<String, String>(256)

    val size: Int get() = table.size

    fun intern(value: String?): String? {
        if (value == null) return null
        table[value]?.let { return it }
        if (table.size < maxEntries) table[value] = value
        return value
    }

    /** Non-null variant for call sites that must keep a non-null type. */
    fun internNonNull(value: String): String {
        table[value]?.let { return it }
        if (table.size < maxEntries) table[value] = value
        return value
    }

    companion object {
        const val DEFAULT_MAX_ENTRIES: Int = 65_536
    }
}
