package io.github.brainage04.spotless.library

import java.util.Locale

enum class InputKind {
    Playlist,
    Album,
    Single,
}

object DownloadInputs {
    fun lines(text: String): List<String> = text.lineSequence().map { it.trim() }.filter { it.isNotEmpty() }.distinct().toList()

    private val url = Regex("""https?://\S+""")

    /** What a share to Spotless asks for: the first URL in the shared [text], or the whole text, trimmed, as a search. */
    fun sharedInput(text: String): String {
        val trimmed = text.trim()
        return url.find(trimmed)?.value?.let(::trimTrailingPunctuation) ?: trimmed
    }

    private const val SENTENCE_END = ".,;:!?'\">"
    private const val OPENING = "([{"
    private const val CLOSING = ")]}"

    internal fun trimTrailingPunctuation(url: String): String {
        val opened = IntArray(OPENING.length)
        val closed = IntArray(CLOSING.length)
        for (char in url) {
            OPENING.indexOf(char).takeIf { it >= 0 }?.let { opened[it]++ }
            CLOSING.indexOf(char).takeIf { it >= 0 }?.let { closed[it]++ }
        }
        var end = url.length
        while (end > 0) {
            val char = url[end - 1]
            val bracket = CLOSING.indexOf(char)
            val keep =
                when {
                    char in SENTENCE_END -> false
                    bracket >= 0 -> opened[bracket] >= closed[bracket]
                    else -> true
                }
            if (keep) break
            if (bracket >= 0) closed[bracket]--
            end--
        }
        return url.substring(0, end)
    }

    fun kind(input: String): InputKind {
        val line = LibraryFormat.trimWhiteSpace(input)
        val lower = line.lowercase(Locale.ROOT)
        val schemeEnd =
            when {
                lower.startsWith("https://") -> 8
                lower.startsWith("http://") -> 7
                else -> return InputKind.Single
            }
        val hostEnd = lower.indexOfAny(charArrayOf('/', '?', '#'), schemeEnd).let { if (it < 0) lower.length else it }
        val host = lower.substring(schemeEnd, hostEnd).removePrefix("www.").removePrefix("m.")
        val path =
            if (hostEnd < lower.length && lower[hostEnd] == '/') {
                lower.substring(hostEnd + 1).substringBefore('?').substringBefore('#')
            } else {
                ""
            }
        return when (host) {
            "open.spotify.com" -> {
                val segments = path.split('/').filter { it.isNotEmpty() }
                val first = segments.firstOrNull().orEmpty()
                when (if (first.startsWith("intl-")) segments.getOrNull(1) else first) {
                    "playlist" -> InputKind.Playlist
                    "album" -> InputKind.Album
                    else -> InputKind.Single
                }
            }
            "youtube.com",
            "music.youtube.com",
            "youtu.be" ->
                when {
                    path.startsWith("browse/mpreb") -> InputKind.Album
                    else -> youTubeList(queryParameter(line, "list"))
                }
            else -> InputKind.Single
        }
    }

    private fun youTubeList(list: String?): InputKind =
        when {
            list.isNullOrEmpty() -> InputKind.Single
            list.startsWith("OLAK5uy_") -> InputKind.Album
            list.startsWith("RDCLAK5uy_") -> InputKind.Playlist
            list.startsWith("RD") -> InputKind.Single
            else -> InputKind.Playlist
        }

    fun saveAsPlaylistsByDefault(lines: List<String>): Boolean = lines.any { kind(it) == InputKind.Playlist }

    fun playlistFromSource(line: String, targetPlaylist: String?, saveAsPlaylists: Boolean): Boolean =
        saveAsPlaylists && targetPlaylist.isNullOrBlank() && kind(line) != InputKind.Single

    private fun queryParameter(url: String, name: String): String? {
        val query = url.substringAfter('?', "").takeIf { '?' in url } ?: return null
        return query.substringBefore('#').split('&').firstNotNullOfOrNull { pair ->
            if (pair.startsWith("$name=")) pair.substring(name.length + 1) else null
        }
    }
}
