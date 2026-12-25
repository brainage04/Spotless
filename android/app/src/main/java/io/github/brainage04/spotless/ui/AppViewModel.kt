package io.github.brainage04.spotless.ui

import android.app.Application
import android.os.Bundle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.SnapshotStateList
import androidx.compose.runtime.toMutableStateList
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.SavedStateHandle
import io.github.brainage04.spotless.SpotlessApp
import io.github.brainage04.spotless.library.LibraryFormat
import io.github.brainage04.spotless.library.Track
import io.github.brainage04.spotless.playback.PlayerConnection
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

enum class Tab(val label: String) {
    Home("Home"),
    Search("Search"),
    Library("Your Library"),
    Downloads("Downloads"),
}

@Serializable
sealed interface Screen {
    @Serializable data object Root : Screen

    @Serializable data class AlbumDetail(val key: String) : Screen

    @Serializable data class ArtistDetail(val name: String) : Screen

    @Serializable data class PlaylistDetail(val name: String) : Screen

    @Serializable data object Settings : Screen
}

/** What Android keeps while the app is closed in the background. */
@Serializable private class SavedScreens(val tab: Tab, val stacks: Map<Tab, List<Screen>>)

// Android refuses more than 1 MB for the whole app: https://developer.android.com/reference/android/os/TransactionTooLargeException
private const val MAX_SAVED_DIALOG_BYTES = 256 * 1024

/** Counted before anything is written: a playlist may hold 250,000 songs, and its list reads each one only when asked. */
internal const val MAX_SAVED_DIALOG_SONGS = 1000

@Serializable
sealed interface DialogRequest {
    @Serializable data class AddToPlaylist(val tracks: List<Track>) : DialogRequest

    @Serializable data class CreatePlaylist(val tracks: List<Track>) : DialogRequest

    @Serializable data class RenamePlaylist(val name: String) : DialogRequest

    @Serializable data class DeletePlaylist(val name: String) : DialogRequest

    @Serializable data class DeleteTrack(val track: Track) : DialogRequest

    /** Null when there is too much of it to save. */
    fun toSaved(): ByteArray? {
        val songs =
            when (this) {
                is AddToPlaylist -> tracks.size
                is CreatePlaylist -> tracks.size
                is RenamePlaylist,
                is DeletePlaylist,
                is DeleteTrack -> 0
            }
        if (songs > MAX_SAVED_DIALOG_SONGS) return null
        return Json.encodeToString(serializer(), this).encodeToByteArray().takeIf { it.size <= MAX_SAVED_DIALOG_BYTES }
    }
}

class AppViewModel(application: Application, state: SavedStateHandle) : AndroidViewModel(application) {
    val app = application as SpotlessApp
    val repository = app.repository
    val covers = app.covers
    val player = PlayerConnection(application, app.playbackState)

    private val restored = state.get<Bundle>(KEY_SAVED)
    private val saved = restored?.getString(KEY_SCREENS)?.let { Json.decodeFromString(SavedScreens.serializer(), it) }
    private val savedDialog =
        restored?.getByteArray(KEY_DIALOG)?.let { Json.decodeFromString(DialogRequest.serializer(), it.decodeToString()) }

    var tab by mutableStateOf(saved?.tab ?: Tab.Home)
        private set

    private val stacks: Map<Tab, SnapshotStateList<Screen>> =
        Tab.entries.associateWith { (saved?.stacks?.get(it) ?: listOf(Screen.Root)).toMutableStateList() }
    var playerExpanded by mutableStateOf(false)
    var queueOpen by mutableStateOf(false)
    var dialog by mutableStateOf(savedDialog)
    var playingFrom by mutableStateOf(app.getSharedPreferences("playback", 0).getString(KEY_CONTEXT, "").orEmpty())
        private set

    var syncthingSetupOpen by mutableStateOf(!app.settings.syncthingSetupSeen)
        private set

    init {
        state.setSavedStateProvider(KEY_SAVED) {
            val screens = SavedScreens(tab, stacks.mapValues { it.value.toList() })
            Bundle().apply {
                putString(KEY_SCREENS, Json.encodeToString(SavedScreens.serializer(), screens))
                putByteArray(KEY_DIALOG, dialog?.toSaved())
            }
        }
    }

    fun openSyncthingSetup() {
        syncthingSetupOpen = true
    }

    fun closeSyncthingSetup() {
        app.settings.syncthingSetupSeen = true
        syncthingSetupOpen = false
    }

    val screen: Screen
        get() = stacks.getValue(tab).last()

    fun select(target: Tab) {
        if (target == tab) {
            stacks.getValue(tab).let { stack -> while (stack.size > 1) stack.removeAt(stack.lastIndex) }
        }
        tab = target
    }

    fun push(screen: Screen) {
        playerExpanded = false
        queueOpen = false
        val stack = stacks.getValue(tab)
        if (stack.last() != screen) stack.add(screen)
    }

    fun back(): Boolean {
        when {
            queueOpen -> queueOpen = false
            playerExpanded -> playerExpanded = false
            stacks.getValue(tab).size > 1 -> stacks.getValue(tab).removeAt(stacks.getValue(tab).lastIndex)
            tab != Tab.Home -> tab = Tab.Home
            else -> return false
        }
        return true
    }

    private val root
        get() = repository.root

    fun play(context: String, tracks: List<Track>, index: Int, shuffle: Boolean? = null) {
        playingFrom = context
        app.getSharedPreferences("playback", 0).edit().putString(KEY_CONTEXT, context).apply()
        player.play(root, tracks, index, shuffle)
    }

    fun playOrToggle(context: String, tracks: List<Track>) {
        if (playingFrom == context && player.ui.value.current != null) player.togglePlay() else play(context, tracks, 0, shuffle = false)
    }

    fun playNext(tracks: List<Track>) = player.playNext(root, tracks)

    fun addToQueue(tracks: List<Track>) = player.addToQueue(root, tracks)

    fun isLiked(path: String): Boolean = path in repository.state.value.liked

    fun toggleLike(track: Track) = repository.setLiked(track, !isLiked(track.path))

    fun openAlbum(track: Track) = push(Screen.AlbumDetail(track.albumKey))

    fun openArtist(name: String) = push(Screen.ArtistDetail(name))

    fun deleteTrack(track: Track) {
        repository.deleteTrack(track) { player.removePath(track.path) }
    }

    fun deletePlaylist(name: String) {
        repository.deletePlaylist(name)
        stacks.values.forEach { stack -> stack.removeAll { it == Screen.PlaylistDetail(name) } }
    }

    fun renamePlaylist(from: String, to: String) {
        repository.renamePlaylist(from, to)
        val renamed = LibraryFormat.playlistFileName(to).removeSuffix(LibraryFormat.PLAYLIST_EXTENSION)
        stacks.values.forEach { stack ->
            stack.replaceAll { if (it == Screen.PlaylistDetail(from)) Screen.PlaylistDetail(renamed) else it }
        }
    }

    override fun onCleared() {
        player.disconnect()
    }

    companion object {
        private const val KEY_CONTEXT = "playingFrom"
        private const val KEY_SAVED = "saved"
        private const val KEY_SCREENS = "screens"
        private const val KEY_DIALOG = "dialog"
    }
}
