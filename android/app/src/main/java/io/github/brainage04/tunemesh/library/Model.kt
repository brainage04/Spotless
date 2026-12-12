package io.github.brainage04.tunemesh.library

import kotlinx.serialization.Serializable

@Serializable
data class RawTags(
    val title: String? = null,
    val artist: String? = null,
    val album: String? = null,
    val albumArtist: String? = null,
    val trackNumber: Int? = null,
    val discNumber: Int? = null,
    val durationMs: Long = 0,
) {
    companion object {
        fun boundedText(value: String): String =
            LibraryFormat.trimWhiteSpace(Limits.cutUtf8(LibraryFormat.trimWhiteSpace(value), Limits.MAX_TAG_TEXT_BYTES))

        fun boundedArtists(value: String): String {
            var count = 0
            for (i in value.indices) {
                if ((value[i] == ';' || value[i] == '\u0000') && ++count == Limits.MAX_ARTISTS) return value.substring(0, i)
            }
            return value
        }
    }
}

@Serializable
data class Track(
    val path: String,
    val title: String,
    val artist: String,
    val album: String,
    val albumArtist: String,
    val trackNumber: Int?,
    val discNumber: Int?,
    val durationMs: Long,
    val size: Long,
    val modifiedMs: Long,
) {
    val albumKey: String
        get() = albumKey(albumArtist, album)

    val directory: String
        get() = path.substringBeforeLast('/', "")

    companion object {
        fun albumKey(albumArtist: String, album: String): String = "$albumArtist\u0000$album"

        fun fromTags(path: String, tags: RawTags, size: Long, modifiedMs: Long): Track {
            fun text(value: String?) = value?.let(RawTags::boundedText)?.takeIf { it.isNotEmpty() }
            val title = text(tags.title) ?: LibraryFormat.titleFromFileName(path.substringAfterLast('/'))
            val artist = text(tags.artist)?.let(RawTags::boundedArtists)?.takeIf { it.isNotBlank() } ?: LibraryFormat.fallbackArtist(path)
            val album = text(tags.album) ?: LibraryFormat.fallbackAlbum(path)
            val albumArtist =
                text(tags.albumArtist)?.let(RawTags::boundedArtists)?.takeIf { it.isNotBlank() } ?: LibraryFormat.firstArtist(artist)
            return Track(
                path = path,
                title = title,
                artist = artist,
                album = album,
                albumArtist = albumArtist,
                trackNumber = tags.trackNumber,
                discNumber = tags.discNumber,
                durationMs = tags.durationMs,
                size = size,
                modifiedMs = modifiedMs,
            )
        }
    }
}

data class Album(
    val key: String,
    val title: String,
    val artist: String,
    val tracks: List<Track>,
    val addedMs: Long,
)

data class Artist(
    val name: String,
    val albums: List<Album>,
    val tracks: List<Track>,
)

data class EntryRef(val position: Int, val key: String)

class PlaylistEntry
private constructor(
    val path: String?,
    private val line: String?,
    val extinf: String?,
    internal val isShared: Boolean,
) {
    val raw: String
        get() = line ?: M3u8.entryLine(checkNotNull(path) { "an entry without a stored line is a library path" })

    val key: String
        get() = path ?: raw

    override fun equals(other: Any?): Boolean = other is PlaylistEntry && path == other.path && raw == other.raw && extinf == other.extinf

    override fun hashCode(): Int = (path.hashCode() * 31 + raw.hashCode()) * 31 + extinf.hashCode()

    @Suppress("NullableToStringCall") // debug text: a missing path or #EXTINF shows as null
    override fun toString(): String = "PlaylistEntry(path=$path, raw=$raw, extinf=$extinf)"

    companion object {
        operator fun invoke(path: String?, raw: String, extinf: String? = null): PlaylistEntry = read(path, raw, extinf, shared = false)

        internal fun read(path: String?, raw: String, extinf: String?, shared: Boolean): PlaylistEntry =
            PlaylistEntry(
                path,
                raw.takeUnless { path != null && raw.length == path.length + 3 && raw == M3u8.entryLine(path) },
                extinf,
                shared,
            )
    }

    internal val isCanonical: Boolean
        get() = line == null
}

class PlaylistEntries
private constructor(
    private val root: String,
    private val shared: Array<String?>,
    private val ends: IntArray,
    private val bytes: ByteArray,
    private val extinfs: Array<String?>?,
    override val size: Int,
) : AbstractList<PlaylistEntry>(), RandomAccess {
    val hasExtinf: Boolean
        get() = extinfs != null

    private fun start(index: Int) = if (index == 0) 0 else ends[index - 1]

    private fun storedLine(index: Int): String {
        val start = start(index)
        return String(bytes, start, ends[index] - start, Charsets.UTF_8)
    }

    private fun isCanonical(index: Int): Boolean = shared[index] != null && start(index) == ends[index]

    private fun check(index: Int) {
        if (index < 0 || index >= size) throw IndexOutOfBoundsException("$index of $size")
    }

    fun path(index: Int): String? {
        check(index)
        return shared[index] ?: M3u8.resolve(storedLine(index), root)
    }

    fun raw(index: Int): String {
        check(index)
        val path = shared[index]
        return if (path != null && isCanonical(index)) M3u8.entryLine(path) else storedLine(index)
    }

    fun key(index: Int): String {
        check(index)
        shared[index]?.let {
            return it
        }
        val line = storedLine(index)
        return M3u8.resolve(line, root) ?: line
    }

    fun extinf(index: Int): String? {
        check(index)
        return extinfs?.get(index)
    }

    override fun get(index: Int): PlaylistEntry {
        check(index)
        val extinf = extinfs?.get(index)
        val path = shared[index]
        if (path != null) {
            val raw = if (isCanonical(index)) M3u8.entryLine(path) else storedLine(index)
            return PlaylistEntry.read(path, raw, extinf, shared = true)
        }
        val line = storedLine(index)
        return PlaylistEntry.read(M3u8.resolve(line, root), line, extinf, shared = false)
    }

    fun builder(capacity: Int = size + 1) = Builder(root, hasExtinf, capacity)

    class Builder(private val root: String, keepExtinf: Boolean, capacity: Int = 16) {
        private var shared = arrayOfNulls<String>(maxOf(capacity, 4))
        private var ends = IntArray(shared.size)
        private var bytes = ByteArray(64)
        private var extinfs: Array<String?>? = if (keepExtinf) arrayOfNulls(shared.size) else null
        private var length = 0
        private var size = 0

        private fun grow() {
            if (size < shared.size) return
            val capacity = shared.size * 2
            shared = shared.copyOf(capacity)
            ends = ends.copyOf(capacity)
            extinfs = extinfs?.copyOf(capacity)
        }

        private fun append(source: ByteArray, from: Int, count: Int) {
            if (length + count > bytes.size) bytes = bytes.copyOf(maxOf(length + count, bytes.size * 2))
            System.arraycopy(source, from, bytes, length, count)
            length += count
        }

        private fun push(path: String?, extinf: String?) {
            shared[size] = path
            ends[size] = length
            extinfs?.set(size, extinf)
            size++
        }

        fun add(entry: PlaylistEntry, libraryPath: String? = entry.path.takeIf { entry.isShared }): Builder {
            grow()
            if (libraryPath == null || !entry.isCanonical) {
                val line = entry.raw.toByteArray(Charsets.UTF_8)
                append(line, 0, line.size)
            }
            push(libraryPath, entry.extinf)
            return this
        }

        fun add(from: PlaylistEntries, index: Int): Builder {
            from.check(index)
            grow()
            val start = from.start(index)
            append(from.bytes, start, from.ends[index] - start)
            push(from.shared[index], from.extinfs?.get(index))
            return this
        }

        fun addAll(from: PlaylistEntries, range: IntRange = 0 until from.size): Builder {
            for (index in range) add(from, index)
            return this
        }

        fun build(): PlaylistEntries =
            PlaylistEntries(root, shared.copyOf(size), ends.copyOf(size), bytes.copyOf(length), extinfs?.copyOf(size), size)
    }

    companion object {
        fun empty(root: String, keepExtinf: Boolean): PlaylistEntries = Builder(root, keepExtinf, 0).build()
    }
}

data class Playlist(
    val name: String,
    val size: Int,
    val artPaths: List<String>,
    val modifiedMs: Long,
    val problem: String? = null,
) {
    val isLikedSongs: Boolean
        get() = name == LibraryFormat.LIKED_SONGS
}

class PlaylistContents(
    val name: String,
    val entries: PlaylistEntries,
    val modifiedMs: Long,
) {
    val isLikedSongs: Boolean
        get() = name == LibraryFormat.LIKED_SONGS
}
