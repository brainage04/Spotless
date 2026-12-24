package io.github.brainage04.spotless.library

import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.io.OutputStream
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.security.DigestInputStream
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.Locale

object AtomicFiles {
    private val random = SecureRandom()

    /** Writes `.~spotless-<random>.tmp` next to [target], syncs it, then renames it over [target]. */
    fun write(target: File, bytes: ByteArray) = write(target) { it.write(bytes) }

    /** [write] of what [writer] writes to the temporary file. */
    fun write(target: File, writer: (OutputStream) -> Unit) {
        val directory = target.absoluteFile.parentFile ?: throw IOException("No parent for $target")
        directory.mkdirs()
        val temp = File(directory, ".~spotless-${randomHex(8)}.tmp")
        try {
            FileOutputStream(temp).use { stream ->
                writer(stream)
                stream.fd.sync()
            }
            Files.move(temp.toPath(), target.toPath(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
        } finally {
            if (temp.exists()) temp.delete()
        }
    }

    fun write(target: File, text: String) = write(target, text.toByteArray(Charsets.UTF_8))

    fun randomHex(length: Int): String {
        val bytes = ByteArray((length + 1) / 2)
        random.nextBytes(bytes)
        return bytes.joinToString("") { "%02x".format(Locale.ROOT, it) }.take(length)
    }
}

class PlaylistException(message: String, cause: Throwable? = null) : Exception(message, cause)

class PlaylistStore(
    private val root: File,
    private val summaries: PlaylistSummaries? = null,
    private val bases: PlaylistBases? = null,
    /** The library's tracks: entries keep their track's ordinal, and writes label library tracks from it. */
    private val library: LibraryIndex = LibraryIndex.EMPTY,
) {
    private val directory
        get() = File(root, LibraryFormat.PLAYLISTS_DIR)

    fun file(name: String): File = File(directory, name + LibraryFormat.PLAYLIST_EXTENSION)

    /** Streams [file]'s entries to [onEntry]; [digest], when given, gets every byte read. */
    private fun stream(file: File, keepExtinf: Boolean, digest: MessageDigest? = null, onEntry: (PlaylistEntry) -> Unit) {
        if (file.length() > Limits.MAX_PLAYLIST_BYTES)
            throw PlaylistTooLargeException("larger than ${Limits.MAX_PLAYLIST_BYTES / (1024 * 1024)} MiB")
        file.inputStream().use { stream ->
            @Suppress("MissingUseCall") // only wraps the stream that `use` closes
            val input = if (digest == null) stream else DigestInputStream(stream, digest)
            M3u8.read(input, root.absolutePath, keepExtinf, library = library, onEntry = onEntry)
        }
    }

    fun list(): List<Playlist> {
        val names =
            directory.list()?.filter { name ->
                name.endsWith(LibraryFormat.PLAYLIST_EXTENSION) && !LibraryFormat.isHidden(name) && !LibraryFormat.isConflictCopy(name)
            } ?: return emptyList()
        val liked = LibraryFormat.LIKED_SONGS + LibraryFormat.PLAYLIST_EXTENSION
        val others = names.filter { it != liked }.sortedWith(String.CASE_INSENSITIVE_ORDER).take(Limits.MAX_PLAYLISTS_LISTED)
        val listed = (if (liked in names) listOf(liked) else emptyList()) + others
        summaries?.retain(listed)
        return listed.mapNotNull { name ->
            val file = File(directory, name)
            if (!file.isFile) null else summaries?.get(file, library) { summary(file) } ?: summary(file)
        }
    }

    private fun summary(file: File): Playlist? {
        val name = file.name.removeSuffix(LibraryFormat.PLAYLIST_EXTENSION)
        var size = 0
        val art = ArrayList<String>(ART_PATHS)
        return try {
            stream(file, keepExtinf = false) { entry ->
                size++
                val path = entry.path
                if (art.size < ART_PATHS && path != null && entry.ordinal >= 0) art += path
            }
            Playlist(name, size, art, file.lastModified())
        } catch (error: PlaylistTooLargeException) {
            Playlist(name, 0, emptyList(), file.lastModified(), problem = "Too large to open on this device (${error.reason})")
        } catch (_: IOException) {
            null
        }
    }

    fun contents(name: String): PlaylistContents? = read(name, keepExtinf = false)

    fun read(name: String): PlaylistContents? = read(name, keepExtinf = true)

    private fun read(name: String, keepExtinf: Boolean, digest: MessageDigest? = null): PlaylistContents? {
        val file = file(name)
        val entries = readFile(file, keepExtinf, digest) ?: return null
        return PlaylistContents(name, entries, file.lastModified())
    }

    private fun readFile(file: File, keepExtinf: Boolean = true, digest: MessageDigest? = null): PlaylistEntries? {
        val entries = PlaylistEntries.Builder(root.absolutePath, keepExtinf, library = library)
        try {
            stream(file, keepExtinf, digest) { entries.add(it) }
        } catch (_: java.io.FileNotFoundException) {
            return null
        }
        return entries.build()
    }

    fun likedPaths(): Set<String> {
        val paths = HashSet<String>()
        try {
            stream(file(LibraryFormat.LIKED_SONGS), keepExtinf = false) { entry -> entry.path?.let(paths::add) }
        } catch (_: java.io.FileNotFoundException) {}
        return paths
    }

    private fun entries(name: String): PlaylistEntries {
        val digest = MessageDigest.getInstance("SHA-256")
        val entries =
            try {
                read(name, keepExtinf = true, digest)?.entries
            } catch (error: PlaylistTooLargeException) {
                throw PlaylistException("\"$name\" is too large to change on this device", error)
            } catch (error: IOException) {
                throw PlaylistException("Cannot read \"$name\": ${error.message ?: error.javaClass.simpleName}", error)
            } ?: return PlaylistEntries.empty(root.absolutePath, keepExtinf = true, library)
        bases?.beforeEdit(fileName(name), entries, digest.digest())
        return entries
    }

    private fun fileName(name: String) = name + LibraryFormat.PLAYLIST_EXTENSION

    private fun write(name: String, entries: List<PlaylistEntry>) {
        val text =
            try {
                M3u8.write(entries) { library.track(it) }
            } catch (error: PlaylistTooLargeException) {
                throw PlaylistException("\"$name\" would be too large (${error.reason})", error)
            }
        val bytes = text.toByteArray(Charsets.UTF_8)
        AtomicFiles.write(file(name), bytes)
        bases?.written(fileName(name), bytes)
    }

    private fun existingName(name: String): String? {
        if (name.equals(LibraryFormat.LIKED_SONGS, ignoreCase = true)) return LibraryFormat.LIKED_SONGS
        return directory.list()?.firstNotNullOfOrNull { fileName ->
            fileName
                .takeIf {
                    it.endsWith(LibraryFormat.PLAYLIST_EXTENSION) && !LibraryFormat.isHidden(it) && !LibraryFormat.isConflictCopy(it)
                }
                ?.removeSuffix(LibraryFormat.PLAYLIST_EXTENSION)
                ?.takeIf { it.equals(name, ignoreCase = true) }
        }
    }

    fun create(name: String): String {
        val fileName = LibraryFormat.playlistFileName(name)
        val finalName = fileName.removeSuffix(LibraryFormat.PLAYLIST_EXTENSION)
        if (name.isBlank()) throw PlaylistException("Enter a playlist name")
        existingName(finalName)?.let { throw PlaylistException("A playlist called \"$it\" already exists") }
        write(finalName, emptyList())
        return finalName
    }

    fun rename(from: String, to: String): String {
        if (from == LibraryFormat.LIKED_SONGS) throw PlaylistException("Liked Songs cannot be renamed")
        if (to.isBlank()) throw PlaylistException("Enter a playlist name")
        val finalName = LibraryFormat.playlistFileName(to).removeSuffix(LibraryFormat.PLAYLIST_EXTENSION)
        if (finalName == from) return from
        existingName(finalName)?.takeIf { it != from }?.let { throw PlaylistException("A playlist called \"$it\" already exists") }
        Files.move(file(from).toPath(), file(finalName).toPath(), StandardCopyOption.ATOMIC_MOVE)
        bases?.rename(fileName(from), fileName(finalName))
        return finalName
    }

    fun delete(name: String) {
        if (name == LibraryFormat.LIKED_SONGS) throw PlaylistException("Liked Songs cannot be deleted")
        if (!file(name).delete() && file(name).exists()) throw PlaylistException("Could not delete \"$name\"")
        bases?.delete(fileName(name))
    }

    fun hasConflictCopies(): Boolean = directory.list()?.any { PlaylistMerge.conflictOf(it) != null } == true

    fun mergeConflicts(now: Long = System.currentTimeMillis(), onStuck: (String) -> Unit = {}): Set<String> {
        val bases = bases ?: return emptySet()
        val copies = HashMap<String, MutableList<String>>()
        for (fileName in directory.list().orEmpty()) {
            val name = PlaylistMerge.conflictOf(fileName)
            if (name != null && isDue(File(directory, fileName), name, now)) copies.getOrPut(name) { ArrayList() } += fileName
        }
        return copies.mapNotNullTo(HashSet()) { (name, names) -> name.takeIf { mergeCopies(bases, name, names, onStuck) } }
    }

    private fun isDue(copy: File, name: String, now: Long): Boolean =
        copy.isFile && now - copy.lastModified() >= CONFLICT_AGE_MS && file(name).isFile

    private fun mergeCopies(bases: PlaylistBases, name: String, names: List<String>, onStuck: (String) -> Unit): Boolean {
        var current = readOrNull(file(name)) ?: return false
        val base = bases.read(fileName(name), root.absolutePath)
        var written: ByteArray? = null
        var skipped = names.size > MAX_COPIES_PER_PASS
        val merged = ArrayList<File>()
        for (copyName in names.sortedWith { a, b -> compareBytes(a.toByteArray(), b.toByteArray()) }.take(MAX_COPIES_PER_PASS)) {
            val copy = File(directory, copyName)
            val result = readOrNull(copy)?.let { withoutLineBreaks(PlaylistMerge.merge(base, current, it)) }
            val bytes = result?.let(::serialised)
            if (result != null && bytes != null) {
                current = result
                written = bytes
                merged += copy
            } else if (copy.exists()) {
                skipped = true
                onStuck(copyName)
            }
        }
        written?.let {
            AtomicFiles.write(file(name), it)
            for (copy in merged) copy.delete()
            if (skipped) bases.written(fileName(name), it) else bases.merged(fileName(name), it)
        }
        return written != null
    }

    private fun withoutLineBreaks(entries: PlaylistEntries): PlaylistEntries {
        fun writable(i: Int) = !LibraryFormat.hasLineBreak(entries.path(i) ?: entries.raw(i))
        if ((0 until entries.size).all(::writable)) return entries
        val kept = entries.builder(entries.size)
        for (i in 0 until entries.size) if (writable(i)) kept.add(entries, i)
        return kept.build()
    }

    private fun readOrNull(file: File): PlaylistEntries? =
        try {
            readFile(file)
        } catch (_: IOException) {
            null
        }

    private fun serialised(entries: PlaylistEntries): ByteArray? =
        try {
            M3u8.write(entries) { null }.toByteArray(Charsets.UTF_8)
        } catch (_: PlaylistTooLargeException) {
            null
        }

    fun add(name: String, tracks: List<Track>) {
        val current = entries(name)
        val updated = current.builder(current.size + tracks.size).addAll(current)
        for (track in tracks) if (M3u8.canWrite(track.path)) updated.add(M3u8.entryFor(track), library.indexOf(track.path))
        write(name, updated.build())
    }

    fun remove(name: String, entry: EntryRef) {
        val entries = entries(name)
        val at = locate(entries, listOf(entry))[0]
        write(name, entries.builder(entries.size).addAll(entries, 0 until at).addAll(entries, at + 1 until entries.size).build())
    }

    fun move(name: String, from: EntryRef, to: EntryRef) {
        val entries = entries(name)
        val (source, target) = locate(entries, listOf(from, to))
        if (source == target) return
        val moved = entries.builder(entries.size)
        if (source < target) {
            moved
                .addAll(entries, 0 until source)
                .addAll(entries, source + 1..target)
                .add(entries, source)
                .addAll(entries, target + 1 until entries.size)
        } else {
            moved
                .addAll(entries, 0 until target)
                .add(entries, source)
                .addAll(entries, target until source)
                .addAll(entries, source + 1 until entries.size)
        }
        write(name, moved.build())
    }

    fun setLiked(track: Track, liked: Boolean) {
        val current = entries(LibraryFormat.LIKED_SONGS)
        val updated = if (liked) like(current, track, library.indexOf(track.path)) else unlike(current, track.path)
        if (updated !== current || !file(LibraryFormat.LIKED_SONGS).exists()) write(LibraryFormat.LIKED_SONGS, updated)
    }

    companion object {
        const val ART_PATHS = 8

        const val CONFLICT_AGE_MS = 10 * 60 * 1000L

        const val MAX_COPIES_PER_PASS = 32

        private fun compareBytes(a: ByteArray, b: ByteArray): Int {
            for (i in 0 until minOf(a.size, b.size)) {
                val order = (a[i].toInt() and 0xFF) - (b[i].toInt() and 0xFF)
                if (order != 0) return order
            }
            return a.size - b.size
        }

        /**
         * Liking inserts the track at the top unless it is already liked ([entries] itself is returned then). [ordinal] is the track's in
         * the entries' library index, or -1.
         */
        fun like(entries: PlaylistEntries, track: Track, ordinal: Int = LibraryIndex.NONE): PlaylistEntries =
            when {
                !M3u8.canWrite(track.path) || (0 until entries.size).any { entries.path(it) == track.path } -> entries
                else -> entries.builder().add(M3u8.entryFor(track), ordinal).addAll(entries).build()
            }

        fun unlike(entries: PlaylistEntries, path: String): PlaylistEntries {
            if ((0 until entries.size).none { entries.path(it) == path }) return entries
            val updated = entries.builder(entries.size)
            for (index in 0 until entries.size) if (entries.path(index) != path) updated.add(entries, index)
            return updated.build()
        }

        fun locate(entries: PlaylistEntries, refs: List<EntryRef>): List<Int> {
            val found = ArrayList<Int>(refs.size)
            for (ref in refs) {
                fun same(i: Int) = i in entries.indices && entries.key(i) == ref.key
                val at =
                    if (same(ref.position) && ref.position !in found) {
                        ref.position
                    } else {
                        entries.indices.firstOrNull { it !in found && same(it) }
                    }
                found += at ?: throw PlaylistException("The playlist changed on another device. Nothing was changed; try again.")
            }
            return found
        }
    }
}
