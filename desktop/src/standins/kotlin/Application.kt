package android.app

import android.content.SharedPreferences

open class Application {
    private val preferences = HashMap<String, SharedPreferences>()

    fun getSharedPreferences(name: String, mode: Int): SharedPreferences {
        require(mode == 0) { "Only private preferences are supported" }
        return preferences.getOrPut(name) { SharedPreferences() }
    }
}
