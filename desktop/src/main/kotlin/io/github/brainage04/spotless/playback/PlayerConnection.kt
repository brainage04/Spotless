package io.github.brainage04.spotless.playback

import android.app.Application
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import io.github.brainage04.spotless.SpotlessApp
import io.github.brainage04.spotless.library.LibraryFormat
import io.github.brainage04.spotless.library.Track
import java.io.File
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update

object QueueItems {
    fun path(item: MediaItem): String = item.mediaId
}

/** The desktop player keeps its own queue, shuffle and repeat between runs. */
class PlaybackState

data class PlayerUiState(
    val queue: List<MediaItem> = emptyList(),
    val currentIndex: Int = -1,
    val showPause: Boolean = false,
    val volume: Float = 0f,
    val durationMs: Long = 0,
    val repeatMode: Int = Player.REPEAT_MODE_OFF,
    val shuffle: Boolean = false,
) {
    val current: MediaItem?
        get() = queue.getOrNull(currentIndex)

    val currentPath: String?
        get() = current?.let(QueueItems::path)
}

/** The Android app's player connection, with the Rust player behind it. */
class PlayerConnection(application: Application, @Suppress("UNUSED_PARAMETER") state: PlaybackState) {
    private val app = application as SpotlessApp

    private val _ui = MutableStateFlow(PlayerUiState())
    val ui: StateFlow<PlayerUiState> = _ui
    private val _position = MutableStateFlow(0L)
    val position: StateFlow<Long> = _position

    /** Queue entries are made when shown: a queue can hold the whole library. */
    private inner class Queue(private val paths: List<String>) : AbstractList<MediaItem>() {
        override val size
            get() = paths.size

        override fun get(index: Int): MediaItem {
            val path = paths[index]
            val track = app.repository.state.value.index.track(path)
            val title = track?.title ?: LibraryFormat.titleFromFileName(path.substringAfterLast('/'))
            return MediaItem(path, MediaMetadata(title, track?.artist, track?.album))
        }
    }

    init {
        SpotlessCore.start(app.settings.libraryRoot.path, ::onEvent) { ms ->
            if (_position.value / 1000 != ms / 1000) _position.value = ms
        }
    }

    private fun onEvent(event: CoreEvent) {
        when (event) {
            is CoreEvent.State ->
                _ui.update { shown ->
                    PlayerUiState(
                        queue = event.queue?.let(::Queue) ?: shown.queue,
                        currentIndex = event.current ?: -1,
                        showPause = event.playing,
                        volume = event.volume,
                        durationMs = event.durationMs,
                        repeatMode =
                            when (event.repeat) {
                                Repeat.Off -> Player.REPEAT_MODE_OFF
                                Repeat.All -> Player.REPEAT_MODE_ALL
                                Repeat.One -> Player.REPEAT_MODE_ONE
                            },
                        shuffle = event.shuffle,
                    )
                }
            CoreEvent.Raise -> app.raiseWindow()
            CoreEvent.CloseWindow -> app.closeWindow()
        }
    }

    fun disconnect() = SpotlessCore.stop()

    @Suppress("UNUSED_PARAMETER") // the player knows its library
    fun play(root: File, tracks: List<Track>, startIndex: Int, shuffle: Boolean? = null) {
        val name = app.viewModel.playingFrom
        SpotlessCore.send(CoreCommand.Play(name, tracks.map(Track::path), startIndex.coerceAtLeast(0), shuffle))
    }

    @Suppress("UNUSED_PARAMETER")
    fun playNext(root: File, tracks: List<Track>) = SpotlessCore.send(CoreCommand.PlayNext(tracks.map(Track::path)))

    @Suppress("UNUSED_PARAMETER")
    fun addToQueue(root: File, tracks: List<Track>) = SpotlessCore.send(CoreCommand.AddToQueue(tracks.map(Track::path)))

    fun removeAt(index: Int) = SpotlessCore.send(CoreCommand.RemoveAt(index))

    fun removePath(path: String) = SpotlessCore.send(CoreCommand.RemovePath(path))

    fun move(from: Int, to: Int) = SpotlessCore.send(CoreCommand.Move(from, to))

    fun skipTo(index: Int) = SpotlessCore.send(CoreCommand.JumpTo(index))

    fun togglePlay() = SpotlessCore.send(CoreCommand.Toggle)

    fun next() = SpotlessCore.send(CoreCommand.Next)

    fun previous() = SpotlessCore.send(CoreCommand.Previous)

    fun seekTo(positionMs: Long) = SpotlessCore.send(CoreCommand.Seek(positionMs / MS_PER_SECOND))

    fun cycleRepeat() = SpotlessCore.send(CoreCommand.CycleRepeat)

    fun toggleShuffle() = SpotlessCore.send(CoreCommand.ToggleShuffle)

    private companion object {
        const val MS_PER_SECOND = 1000.0
    }
}
