@file:Suppress("PackageDirectoryMismatch")

package android.content

/** Holds the values for one run: the window keeps nothing of its own, the player saves its queue itself. */
class SharedPreferences {
    private val values = java.util.concurrent.ConcurrentHashMap<String, String>()

    fun getString(key: String, default: String?): String? = values[key] ?: default

    fun edit() = Editor()

    inner class Editor {
        fun putString(key: String, value: String) = apply { values[key] = value }

        fun apply() = Unit
    }
}
