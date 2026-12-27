@file:Suppress("PackageDirectoryMismatch")

package android.util

open class LruCache<K : Any, V : Any>(private val maxSize: Int) {
    private val entries = LinkedHashMap<K, V>(16, 0.75f, true)
    private var size = 0

    protected open fun sizeOf(key: K, value: V): Int = 1

    @Synchronized fun get(key: K): V? = entries[key]

    @Synchronized
    fun put(key: K, value: V) {
        size += sizeOf(key, value)
        entries.put(key, value)?.let { size -= sizeOf(key, it) }
        val oldest = entries.iterator()
        while (size > maxSize && oldest.hasNext()) {
            val (k, v) = oldest.next()
            size -= sizeOf(k, v)
            oldest.remove()
        }
    }
}
