package io.github.brainage04.tunemesh.data

import android.os.Environment
import android.os.FileObserver
import android.util.Log
import io.github.brainage04.tunemesh.library.DownloadList
import io.github.brainage04.tunemesh.library.DownloadStore
import io.github.brainage04.tunemesh.library.Downloader
import io.github.brainage04.tunemesh.library.EntryRef
import io.github.brainage04.tunemesh.library.LibraryFormat
import io.github.brainage04.tunemesh.library.LibraryIndex
import io.github.brainage04.tunemesh.library.LibraryUris
import io.github.brainage04.tunemesh.library.Playlist
import io.github.brainage04.tunemesh.library.PlaylistBases
import io.github.brainage04.tunemesh.library.PlaylistContents
import io.github.brainage04.tunemesh.library.PlaylistStore
import io.github.brainage04.tunemesh.library.PlaylistSummaries
import io.github.brainage04.tunemesh.library.RawTags
import io.github.brainage04.tunemesh.library.Stignore
import io.github.brainage04.tunemesh.library.Track
import java.io.File
import java.io.IOException
import java.util.Locale
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

data class LibraryState(
    val root: File,
    val hasAccess: Boolean,
    val loaded: Boolean = false,
    val scanning: Boolean = false,
    val index: LibraryIndex = LibraryIndex.EMPTY,
    val playlists: List<Playlist> = emptyList(),
    val liked: Set<String> = emptySet(),
    val openPlaylist: PlaylistContents? = null,
    val downloads: DownloadList = DownloadList.EMPTY,
    val downloader: Downloader = Downloader.None,
    val downloadsError: String? = null,
    val error: String? = null,
) {
    fun playlist(name: String): Playlist? =
        playlists.firstOrNull { it.name == name } ?: if (name == LibraryFormat.LIKED_SONGS) Playlist(name, 0, emptyList(), 0) else null

    val likedSongs: Playlist?
        get() = playlists.firstOrNull { it.isLikedSongs }
}

class LibraryRepository(
    private val settings: AppSettings,
    private val scanner: LibraryScanner,
    private val playlistBases: File,
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val scanMutex = Mutex()
    private val _state = MutableStateFlow(LibraryState(settings.libraryRoot, hasAccess()))
    val state: StateFlow<LibraryState> = _state
    private val _messages = MutableSharedFlow<String>(extraBufferCapacity = 8)
    val messages: SharedFlow<String> = _messages

    private var observers: List<FileObserver> = emptyList()
    private var observedDirectories: Set<File> = emptySet()
    private var foregroundJob: Job? = null
    @Volatile private var foreground = false
    private var pendingRefresh: Job? = null
    private val refreshGate = RefreshGate(scanMutex)
    private val openSlot = OpenPlaylistSlot()
    private var likedStamp: Pair<Long, Long>? = null
    private var openStamp: Pair<Long, Long>? = null
    private val stuckCopies: MutableSet<String> = java.util.concurrent.ConcurrentHashMap.newKeySet()

    val root: File
        get() = _state.value.root

    private val summaries = PlaylistSummaries()
    private var storeFor: Pair<File, LibraryIndex>? = null
    private var store: PlaylistStore? = null

    private val playlistStore: PlaylistStore
        @Synchronized
        get() {
            val state = _state.value
            val key = state.root to state.index
            store
                ?.takeIf { key == storeFor }
                ?.let {
                    return it
                }
            val index = state.index
            return PlaylistStore(state.root, summaries, PlaylistBases(File(playlistBases, libraryKey(state.root)))) { index.byPath[it] }
                .also {
                    store = it
                    storeFor = key
                }
        }

    private val downloadStore
        get() = DownloadStore(root)

    fun hasAccess(): Boolean = Environment.isExternalStorageManager()

    fun track(path: String): Track? {
        val root = root
        val resolved = LibraryUris.resolvePath(path, root) ?: return null
        _state.value.index.byPath[resolved]?.let {
            return it
        }
        val file = File(root, resolved)
        if (!file.isFile) return null
        return Track.fromTags(resolved, RawTags(), file.length(), file.lastModified())
    }

    fun start() {
        scope.launch {
            val cached = scanner.cachedTracks(root)
            if (cached.isNotEmpty() && !_state.value.loaded) {
                _state.update { it.copy(index = LibraryIndex(cached), loaded = true) }
            }
            refresh()
        }
    }

    fun setForeground(foreground: Boolean) {
        foregroundJob?.cancel()
        this.foreground = foreground
        if (!foreground) {
            stopObserving()
            return
        }
        foregroundJob = scope.launch {
            refresh()
            var ticks = 0
            while (isActive) {
                delay(DOWNLOAD_POLL_MS)
                ticks++
                if (ticks % (LIBRARY_POLL_MS / DOWNLOAD_POLL_MS) == 0L) refresh() else refreshDownloads()
            }
        }
    }

    fun refreshAsync() {
        scope.launch { refresh() }
    }

    suspend fun refresh() {
        refreshGate.run(::refreshLocked)
    }

    private fun refreshLocked() {
        val access = hasAccess()
        val root = settings.libraryRoot
        if (!access) {
            _state.update { it.copy(root = root, hasAccess = false) }
            return
        }
        _state.update { it.copy(root = root, hasAccess = true, scanning = true) }
        try {
            ensureRoot(root)
            val result = scanner.scan(root)
            // Keep the existing index reference when unchanged so Compose screens do not recompose on periodic rescans.
            val current = _state.value.index
            val index = if (result.tracks == current.tracks) current else LibraryIndex(result.tracks)
            _state.update { it.copy(index = index, loaded = true, error = null) }
            reloadPlaylists()
            if (playlistStore.hasConflictCopies()) {
                mutate {
                    playlistStore.mergeConflicts { copy ->
                        if (stuckCopies.add(copy)) {
                            Log.w(TAG, "Playlists/$copy cannot be merged; it stays (holding the base) until it can be or is deleted")
                        }
                    }
                }
            }
            reloadDownloads()
            observe(result.directories)
        } catch (error: IOException) {
            _state.update { it.copy(loaded = true, error = error.message ?: "Cannot read $root") }
        } finally {
            _state.update { it.copy(scanning = false) }
        }
    }

    private fun ensureRoot(root: File) {
        if (!root.isDirectory && !root.mkdirs()) throw IOException("Cannot create $root")
        try {
            Stignore.ensure(root)
        } catch (error: IOException) {
            Log.w(TAG, "Cannot update $root/.stignore", error)
        }
    }

    private fun reloadPlaylists(changed: Set<String>? = emptySet()) {
        if (changed == null) summaries.clear() else summaries.forget(changed.map { it + LibraryFormat.PLAYLIST_EXTENSION })
        val store = playlistStore
        val playlists = store.list()
        _state.update { it.copy(playlists = playlists) }

        val likedFile = store.file(LibraryFormat.LIKED_SONGS)
        val liked = stamp(likedFile)
        if (changed == null || LibraryFormat.LIKED_SONGS in changed || liked != likedStamp) {
            likedStamp = liked
            val paths =
                try {
                    store.likedPaths()
                } catch (error: IOException) {
                    Log.w(TAG, "Cannot read Liked Songs", error)
                    emptySet()
                }
            _state.update { it.copy(liked = paths) }
        }
        reloadOpenPlaylist(force = changed == null || openSlot.current.name in changed)
    }

    private fun stamp(file: File): Pair<Long, Long> = file.lastModified() to file.length()

    private fun reloadOpenPlaylist(force: Boolean) {
        val ticket = openSlot.current
        val name = ticket.name
        if (name == null) {
            openSlot.ifCurrent(ticket) {
                openStamp = null
                _state.update { it.copy(openPlaylist = null) }
            }
            return
        }
        val store = playlistStore
        val stamp = stamp(store.file(name))
        if (!force && stamp == openStamp && _state.value.openPlaylist?.name == name) return
        val contents =
            try {
                store.contents(name)
            } catch (error: IOException) {
                Log.w(TAG, "Cannot read playlist $name", error)
                null
            }
        openSlot.ifCurrent(ticket) {
            openStamp = stamp
            _state.update { it.copy(openPlaylist = contents) }
        }
    }

    fun openPlaylist(name: String) {
        if (!openSlot.open(name) && _state.value.openPlaylist?.name == name) return
        scope.launch { scanMutex.withLock { reloadOpenPlaylist(force = true) } }
    }

    fun closePlaylist(name: String) {
        openSlot.close(name) {
            openStamp = null
            _state.update { state -> if (state.openPlaylist?.name == name) state.copy(openPlaylist = null) else state }
        }
    }

    @Suppress("TooGenericExceptionCaught") // anything a synced file makes the reader throw is reported, never fatal
    private fun reloadDownloads() {
        try {
            val store = downloadStore
            val downloads = store.list()
            val downloader = Downloader.of(store.worker())
            _state.update { it.copy(downloads = downloads, downloader = downloader, downloadsError = null) }
        } catch (error: RuntimeException) {
            Log.w(TAG, "Cannot read the downloads", error)
            _state.update { it.copy(downloadsError = "Cannot read the downloads: ${error.message ?: error.javaClass.simpleName}") }
        } catch (error: OutOfMemoryError) {
            _state.update { it.copy(downloads = DownloadList.EMPTY, downloadsError = "Not enough memory to read the downloads") }
            Log.w(TAG, "Out of memory reading the downloads", error)
        }
    }

    private suspend fun refreshDownloads() =
        withContext(Dispatchers.IO) {
            if (_state.value.hasAccess) reloadDownloads()
        }

    @Synchronized
    private fun observe(libraryDirectories: List<File>) {
        if (!foreground) return
        val directories =
            (libraryDirectories +
                    listOf(
                        File(root, LibraryFormat.PLAYLISTS_DIR),
                        File(root, "${LibraryFormat.STATE_DIR}/requests"),
                        File(root, "${LibraryFormat.STATE_DIR}/status"),
                    ))
                .filter { it.isDirectory }
                .toSet()
        if (directories == observedDirectories) return
        stopObserving()
        val mask =
            FileObserver.CREATE or FileObserver.DELETE or FileObserver.MOVED_FROM or FileObserver.MOVED_TO or FileObserver.CLOSE_WRITE
        observers = directories.map { directory ->
            object : FileObserver(directory, mask) {
                    override fun onEvent(event: Int, path: String?) {
                        if (path == null || path.startsWith(".~tunemesh-") || path.startsWith(".syncthing.")) return
                        scheduleRefresh()
                    }
                }
                .also { it.startWatching() }
        }
        observedDirectories = directories
    }

    @Synchronized
    private fun stopObserving() {
        observers.forEach { it.stopWatching() }
        observers = emptyList()
        observedDirectories = emptySet()
    }

    private fun scheduleRefresh() {
        pendingRefresh?.cancel()
        pendingRefresh = scope.launch {
            delay(800)
            refresh()
        }
    }

    fun setLibraryRoot(path: String) {
        val file = File(path.trim())
        settings.libraryRoot = file
        _state.update { LibraryState(file, hasAccess()) }
        stopObserving()
        start()
    }

    private val mutations = Dispatchers.IO.limitedParallelism(1)

    @Suppress("TooGenericExceptionCaught") // any failed change is reported instead of ending the app; action does not suspend
    private fun mutate(action: () -> Set<String>) {
        scope.launch(mutations) {
            val changed =
                try {
                    action()
                } catch (error: Exception) {
                    _messages.tryEmit(error.message ?: error.toString())
                    null
                }
            scanMutex.withLock { reloadPlaylists(changed) }
        }
    }

    fun setLiked(track: Track, liked: Boolean) {
        _state.update { state -> state.copy(liked = if (liked) state.liked + track.path else state.liked - track.path) }
        mutate {
            playlistStore.setLiked(track, liked)
            setOf(LibraryFormat.LIKED_SONGS)
        }
    }

    fun createPlaylist(name: String, tracks: List<Track> = emptyList()) = mutate {
        val created = playlistStore.create(name)
        if (tracks.isNotEmpty()) playlistStore.add(created, tracks)
        _messages.tryEmit(if (tracks.isEmpty()) "Created \"$created\"" else "Added to \"$created\"")
        setOf(created)
    }

    fun renamePlaylist(from: String, to: String) = mutate { setOf(from, playlistStore.rename(from, to)) }

    fun deletePlaylist(name: String) = mutate {
        playlistStore.delete(name)
        setOf(name)
    }

    fun addToPlaylist(name: String, tracks: List<Track>) = mutate {
        playlistStore.add(name, tracks)
        _messages.tryEmit("Added to \"$name\"")
        setOf(name)
    }

    fun removeFromPlaylist(name: String, entry: EntryRef) = mutate {
        playlistStore.remove(name, entry)
        setOf(name)
    }

    fun movePlaylistEntry(name: String, from: EntryRef, to: EntryRef) = mutate {
        playlistStore.move(name, from, to)
        setOf(name)
    }

    fun deleteTrack(track: Track, onDeleted: () -> Unit) {
        scope.launch {
            val file = File(root, track.path)
            if (file.delete() || !file.exists()) {
                withContext(Dispatchers.Main) { onDeleted() }
                _messages.tryEmit("Deleted \"${track.title}\"")
                refresh()
            } else {
                _messages.tryEmit("Could not delete \"${track.title}\"")
            }
        }
    }

    fun submitDownloads(text: String, playlist: String?, saveAsPlaylists: Boolean, onDone: (Result<Int>) -> Unit = {}) {
        scope.launch {
            val result = runCatching {
                ensureRoot(root)
                downloadStore.submitAll(text, playlist, saveAsPlaylists, settings.deviceName).size
            }
            result.exceptionOrNull()?.let { _messages.tryEmit(it.message ?: it.toString()) }
            if (_state.value.hasAccess) reloadDownloads()
            withContext(Dispatchers.Main) { onDone(result) }
        }
    }

    fun cancelDownload(id: String) = scope.launch {
        downloadStore.cancel(id)
        reloadDownloads()
    }

    fun clearFinishedDownloads() = scope.launch {
        downloadStore.clearFinished()
        reloadDownloads()
    }

    companion object {
        private const val TAG = "TuneMesh"

        private const val LIBRARY_KEY_BYTES = 8

        fun libraryKey(root: File): String =
            PlaylistBases.sha256(root.absolutePath.toByteArray(Charsets.UTF_8)).take(LIBRARY_KEY_BYTES).joinToString("") {
                "%02x".format(Locale.ROOT, it)
            }

        private const val DOWNLOAD_POLL_MS = 3_000L
        private const val LIBRARY_POLL_MS = 60_000L
    }
}
