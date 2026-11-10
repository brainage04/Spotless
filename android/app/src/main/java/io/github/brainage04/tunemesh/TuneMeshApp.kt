package io.github.brainage04.tunemesh

import android.app.Application
import android.graphics.Paint
import io.github.brainage04.tunemesh.data.AppSettings
import io.github.brainage04.tunemesh.data.CoverLoader
import io.github.brainage04.tunemesh.data.LibraryRepository
import io.github.brainage04.tunemesh.data.LibraryScanner
import io.github.brainage04.tunemesh.playback.PlaybackState
import java.io.File

class TuneMeshApp : Application() {
    val settings by lazy { AppSettings(this) }
    val repository by lazy { LibraryRepository(settings, LibraryScanner(File(filesDir, "tag-cache.json"))) }
    val covers by lazy { CoverLoader(File(cacheDir, "covers")) }
    val playbackState by lazy { PlaybackState(this) }

    override fun onCreate() {
        super.onCreate()
        // The first text layout loads the system font from storage, which took up to 160 ms of the first screen's frame on the
        // emulator; this loads it while the activity starts.
        Thread({ Paint().measureText("TuneMesh") }, "font-warmup").start()
        // THROWAWAY (phone benchmark): the .bench copy may be asked to generate its library instead of starting.
        if (settings.benchMode &&
            runCatching {
                    Class.forName("io.github.brainage04.tunemesh.BenchGenerator").getMethod("maybeGenerate", Application::class.java).invoke(null, this)
                        as Boolean
                }
                .getOrDefault(false)
        )
            return
        repository.start()
    }
}
