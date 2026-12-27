@file:Suppress("PackageDirectoryMismatch")

package androidx.lifecycle

import android.app.Application

abstract class AndroidViewModel(@Suppress("unused") val application: Application) {
    protected open fun onCleared() = Unit
}
