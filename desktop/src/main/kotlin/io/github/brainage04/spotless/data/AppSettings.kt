package io.github.brainage04.spotless.data

import java.io.File

class AppSettings(var libraryRoot: File) {
    /** The GTK app's assistant sets Syncthing up. */
    var syncthingSetupSeen = true

    /** Named in download requests, which this window does not make. */
    val deviceName: String
        get() = error("this window requests no downloads")
}
