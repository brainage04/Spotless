@file:Suppress("PackageDirectoryMismatch")

package android.util

object Log {
    fun w(tag: String, message: String, error: Throwable? = null) = System.err.println("$tag: $message" + error?.let { ": $it" }.orEmpty())
}
