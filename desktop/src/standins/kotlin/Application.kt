@file:Suppress("PackageDirectoryMismatch")

package android.app

import android.content.SharedPreferences

open class Application {
    private val preferences = HashMap<String, SharedPreferences>()

    @Suppress("UNUSED_PARAMETER") fun getSharedPreferences(name: String, mode: Int) = preferences.getOrPut(name) { SharedPreferences() }
}
