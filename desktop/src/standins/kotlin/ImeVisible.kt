@file:Suppress("PackageDirectoryMismatch")

package androidx.compose.foundation.layout

/** A desktop has no on-screen keyboard. */
val WindowInsets.Companion.isImeVisible: Boolean
    get() = false
