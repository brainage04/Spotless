package io.github.brainage04.spotless

import android.app.Application
import androidx.lifecycle.SavedStateHandle
import io.github.brainage04.spotless.data.AppSettings
import io.github.brainage04.spotless.data.CoverLoader
import io.github.brainage04.spotless.data.LibraryRepository
import io.github.brainage04.spotless.data.LibraryScanner
import io.github.brainage04.spotless.playback.PlaybackState
import io.github.brainage04.spotless.ui.AppViewModel
import java.io.File

class SpotlessApp(root: File, stateDir: File, cacheDir: File) : Application() {
    val settings = AppSettings(root)
    val repository = LibraryRepository(settings, LibraryScanner(stateDir), File(stateDir, "playlist-base"))
    val covers = CoverLoader(File(cacheDir, "covers"), keepJpeg = System.getenv("SPOTLESS_BENCH_JPEG") == "1")
    val playbackState = PlaybackState()

    @Volatile var raiseWindow: () -> Unit = {}
    @Volatile var closeWindow: () -> Unit = {}

    lateinit var viewModel: AppViewModel
        private set

    fun start() {
        viewModel = AppViewModel(this, SavedStateHandle())
        repository.start()
        repository.setForeground(true)
    }
}
