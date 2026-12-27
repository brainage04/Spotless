package io.github.brainage04.spotless.ui

import androidx.lifecycle.SavedStateHandle
import androidx.savedstate.SavedState
import androidx.savedstate.read
import androidx.savedstate.savedState

internal fun SavedStateHandle.restoredScreens() = get<SavedState>("saved")?.read {
    getStringOrNull("screens") to getStringOrNull("dialog")?.encodeToByteArray()
}

internal fun SavedStateHandle.saveScreens(snapshot: () -> Pair<String, ByteArray?>) {
    setSavedStateProvider("saved") {
        val (screens, dialog) = snapshot()
        savedState {
            putString("screens", screens)
            if (dialog != null) putString("dialog", dialog.decodeToString())
        }
    }
}
