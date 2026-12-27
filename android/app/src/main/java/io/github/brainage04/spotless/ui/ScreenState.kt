package io.github.brainage04.spotless.ui

import android.os.Bundle
import androidx.lifecycle.SavedStateHandle

private const val KEY_SAVED = "saved"
private const val KEY_SCREENS = "screens"
private const val KEY_DIALOG = "dialog"

internal fun SavedStateHandle.restoredScreens() = get<Bundle>(KEY_SAVED)?.let { it.getString(KEY_SCREENS) to it.getByteArray(KEY_DIALOG) }

internal fun SavedStateHandle.saveScreens(snapshot: () -> Pair<String, ByteArray?>) {
    setSavedStateProvider(KEY_SAVED) {
        val (screens, dialog) = snapshot()
        Bundle().apply {
            putString(KEY_SCREENS, screens)
            putByteArray(KEY_DIALOG, dialog)
        }
    }
}
