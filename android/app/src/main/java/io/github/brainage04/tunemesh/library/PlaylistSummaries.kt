package io.github.brainage04.tunemesh.library

import java.io.File

class PlaylistSummaries {
    private data class Key(val modifiedMs: Long, val length: Long, val lookup: Any)

    private val entries = HashMap<String, Pair<Key, Playlist?>>()

    @Synchronized
    fun get(file: File, lookup: Any, read: () -> Playlist?): Playlist? {
        val key = Key(file.lastModified(), file.length(), lookup)
        entries[file.name]?.let { (cached, playlist) -> if (cached == key) return playlist }
        val playlist = read()
        entries[file.name] = key to playlist
        return playlist
    }

    @Synchronized fun clear() = entries.clear()

    @Synchronized
    fun forget(names: Collection<String>) {
        entries.keys.removeAll(names.toSet())
    }

    @Synchronized
    fun retain(names: Collection<String>) {
        val keep = names.toHashSet()
        entries.keys.retainAll(keep)
    }
}
