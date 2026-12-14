package io.github.brainage04.tunemesh.library

import java.io.ByteArrayInputStream
import java.io.IOException
import java.io.InputStream

class PlaylistTooLargeException(val reason: String) : IOException(reason)

object M3u8 {
    private const val HEADER = "#EXTM3U"
    private const val EXTINF = "#EXTINF:"

    fun parse(text: String, root: String): List<PlaylistEntry> {
        val entries = ArrayList<PlaylistEntry>()
        read(ByteArrayInputStream(text.toByteArray(Charsets.UTF_8)), root, keepExtinf = true) { entries += it }
        return entries
    }

    fun read(
        input: InputStream,
        root: String,
        keepExtinf: Boolean,
        maxBytes: Long = Limits.MAX_PLAYLIST_BYTES,
        maxEntries: Int = Limits.MAX_PLAYLIST_ENTRIES,
        canonical: (String) -> String? = { null },
        onEntry: (PlaylistEntry) -> Unit,
    ) {
        val buffer = ByteArray(64 * 1024)
        var line = ByteArray(256)
        var lineLength = 0
        var total = 0L
        var first = true
        var entries = 0
        var pendingExtinf: String? = null

        fun endLine() {
            var end = lineLength
            while (end > 0 && line[end - 1] == '\r'.code.toByte()) end--
            var text = String(line, 0, end, Charsets.UTF_8)
            lineLength = 0
            if (first) {
                first = false
                text = text.removePrefix("\uFEFF")
            }
            if (LibraryFormat.trimWhiteSpace(text).isEmpty()) return
            if (text.startsWith("#")) {
                if (text.startsWith(EXTINF)) pendingExtinf = if (keepExtinf) boundedExtinf(text) else null
                return
            }
            if (++entries > maxEntries) throw PlaylistTooLargeException("more than $maxEntries entries")
            val resolved = resolve(text, root)
            val shared = resolved?.let(canonical)
            onEntry(PlaylistEntry.read(shared ?: resolved, text, pendingExtinf, shared = shared != null))
            pendingExtinf = null
        }

        fun append(from: Int, to: Int) {
            val keep = minOf(to - from, Limits.MAX_PLAYLIST_LINE_BYTES - lineLength)
            for (i in from + keep until to) {
                if (buffer[i] != '\r'.code.toByte())
                    throw PlaylistTooLargeException("a line is longer than ${Limits.MAX_PLAYLIST_LINE_BYTES / 1024} KiB")
            }
            if (keep <= 0) return
            if (lineLength + keep > line.size)
                line = line.copyOf(minOf(maxOf(lineLength + keep, line.size * 2), Limits.MAX_PLAYLIST_LINE_BYTES))
            System.arraycopy(buffer, from, line, lineLength, keep)
            lineLength += keep
        }

        var pending = false
        while (true) {
            val count = input.read(buffer)
            if (count < 0) break
            total += count
            if (total > maxBytes) throw PlaylistTooLargeException("larger than ${maxBytes / (1024 * 1024)} MiB")
            var start = 0
            for (i in 0 until count) {
                if (buffer[i] != '\n'.code.toByte()) continue
                append(start, i)
                endLine()
                pending = false
                start = i + 1
            }
            append(start, count)
            if (start < count) pending = true
        }
        if (pending) endLine()
    }

    fun resolve(line: String, root: String): String? {
        val rest: String
        val relative: Boolean
        if (line.startsWith("/")) {
            val trimmedRoot = root.trimEnd('/')
            if (!line.startsWith(trimmedRoot) || !line.startsWith("/", trimmedRoot.length)) return null
            rest = line.substring(trimmedRoot.length + 1)
            relative = false
        } else {
            rest = line
            relative = true
        }
        if (relative && rest.startsWith("../") && isClean(rest, 3)) return rest.substring(3)
        if (!relative && isClean(rest, 0)) return rest
        val segments = ArrayList<String>()
        if (relative) segments += LibraryFormat.PLAYLISTS_DIR
        for (segment in rest.split('/')) {
            when (segment) {
                "",
                "." -> Unit
                ".." -> if (segments.isEmpty()) return null else segments.removeAt(segments.lastIndex)
                else -> segments += segment
            }
        }
        return segments.takeIf { it.isNotEmpty() }?.joinToString("/")
    }

    private fun isClean(value: String, from: Int): Boolean {
        if (from >= value.length) return false
        var start = from
        while (true) {
            val slash = value.indexOf('/', start)
            val end = if (slash < 0) value.length else slash
            val length = end - start
            if (length == 0) return false
            if (value[start] == '.' && (length == 1 || (length == 2 && value[start + 1] == '.'))) return false
            if (slash < 0) return true
            start = slash + 1
        }
    }

    fun entryLine(path: String): String = "../$path"

    fun canWrite(path: String): Boolean = !LibraryFormat.hasLineBreak(path)

    fun entryFor(track: Track): PlaylistEntry = PlaylistEntry(path = track.path, raw = entryLine(track.path), extinf = extinf(track))

    fun extinf(track: Track): String = "$EXTINF${durationSeconds(track) ?: -1},${cleanLabel("${track.artist} - ${track.title}")}"

    private fun durationSeconds(track: Track): Long? = if (track.durationMs > 0) (track.durationMs + 500) / 1000 else null

    fun cleanLabel(label: String): String =
        LibraryFormat.trimWhiteSpace(
            Limits.cutUtf8(LibraryFormat.trimWhiteSpace(label.replace('\n', ' ').replace('\r', ' ')), Limits.MAX_LABEL_BYTES)
        )

    private fun boundedExtinf(line: String): String {
        if (line.length <= Limits.MAX_LABEL_BYTES / 3 + EXTINF.length) return line
        val (duration, label) = parseExtinf(line)
        return "$EXTINF${duration ?: -1}," + Limits.cutUtf8(label.orEmpty(), Limits.MAX_LABEL_BYTES)
    }

    private val durationPattern = Regex("[+-]?[0-9]+")

    private const val MAX_DURATION = (1L shl 31) - 2

    private fun parseExtinf(line: String): Pair<Long?, String?> {
        val info = line.removePrefix(EXTINF)
        val duration =
            LibraryFormat.trimWhiteSpace(info.substringBefore(','))
                .takeIf(durationPattern::matches)
                ?.toLongOrNull()
                ?.takeIf { it >= 0 }
                ?.coerceAtMost(MAX_DURATION)
        val label = LibraryFormat.trimWhiteSpace(info.substringAfter(',', "")).takeIf { it.isNotEmpty() }
        return duration to label
    }

    fun write(entries: List<PlaylistEntry>, lookup: (String) -> Track?): String {
        if (entries.size > Limits.MAX_PLAYLIST_ENTRIES) throw PlaylistTooLargeException("more than ${Limits.MAX_PLAYLIST_ENTRIES} entries")
        var bytes = 0L
        val text = buildString {
            fun line(value: String) {
                val length = Limits.utf8Length(value)
                if (length > Limits.MAX_PLAYLIST_LINE_BYTES)
                    throw PlaylistTooLargeException("a line is longer than ${Limits.MAX_PLAYLIST_LINE_BYTES / 1024} KiB")
                append(value).append('\n')
                bytes += length + 1
                if (bytes > Limits.MAX_PLAYLIST_BYTES)
                    throw PlaylistTooLargeException("larger than ${Limits.MAX_PLAYLIST_BYTES / (1024 * 1024)} MiB")
            }
            line(HEADER)
            for (entry in entries) {
                val path = entry.path
                if (LibraryFormat.hasLineBreak(path ?: entry.raw)) continue
                val track = path?.let(lookup)
                val (readDuration, readLabel) = entry.extinf?.let(::parseExtinf) ?: (null to null)
                val duration = track?.let(::durationSeconds) ?: readDuration
                val label =
                    when {
                        track != null -> cleanLabel("${track.artist} - ${track.title}")
                        readLabel != null -> cleanLabel(readLabel)
                        else -> cleanLabel(LibraryFormat.titleFromFileName((path ?: entry.raw).substringAfterLast('/')))
                    }
                line("$EXTINF${duration ?: -1},$label")
                line(if (path != null) entryLine(path) else entry.raw)
            }
        }
        return text
    }
}
