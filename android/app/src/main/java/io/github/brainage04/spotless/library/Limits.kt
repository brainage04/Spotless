package io.github.brainage04.spotless.library

import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.nio.file.Files
import java.nio.file.LinkOption
import java.nio.file.attribute.BasicFileAttributes

class TooLargeException(message: String) : IOException(message)

/**
 * Every limit on what this app reads from the synced library folder and shows of it: `docs/library-format.md`, "Limits" (spotless-core:
 * `spotless_core::limits`). Any device that shares the folder can write these files, so every read is bounded. Sizes are UTF-8 bytes; text
 * is cut at a character boundary.
 */
object Limits {
    const val MAX_JSON_BYTES = 1024 * 1024

    const val MAX_STIGNORE_BYTES = 1024 * 1024

    const val MAX_REQUEST_INPUT_BYTES = 8 * 1024

    const val MAX_REQUEST_PLAYLIST_BYTES = 1024

    const val MAX_DOWNLOAD_ID_BYTES = 64

    const val MAX_TIMESTAMP_BYTES = 64

    const val MAX_DEVICE_NAME_BYTES = 1024

    const val MAX_DOWNLOADS_READ = 200

    const val MAX_STATUS_TEXT_BYTES = 1024

    const val MAX_STATUS_MESSAGE_BYTES = 4 * 1024

    const val MAX_STATUS_WARNINGS = 50

    const val MAX_STATUS_FAILURES = 200

    const val MAX_STATUS_TRACKS = 10_000

    const val MAX_PLAYLIST_BYTES = 32L * 1024 * 1024

    const val MAX_PLAYLIST_ENTRIES = 250_000

    const val MAX_PLAYLIST_LINE_BYTES = 32 * 1024

    const val MAX_PLAYLISTS_LISTED = 1_000

    const val MAX_LABEL_BYTES = 1024

    const val MAX_TAG_TEXT_BYTES = 1024

    const val MAX_ARTISTS = 32

    const val MAX_TAG_ITEM_BYTES = 16 * 1024 * 1024

    const val MAX_COVER_BYTES = 16 * 1024 * 1024

    const val MAX_COVER_SIDE = 5_000

    const val MAX_DEPTH = 64

    const val MAX_FOLDER_ENTRIES = 100_000

    const val MAX_AUDIO_FILES = 250_000

    const val SHOWN_LINE_CHARS = 300

    const val SHOWN_MESSAGE_CHARS = 2_000

    const val SHOWN_MESSAGE_LINES = 20

    const val SHOWN_LIST_ROWS = 200

    @Suppress("SpreadOperator") // copies an array of at most one option
    fun readBytes(file: File, max: Int, followLinks: Boolean = true): ByteArray {
        val options = if (followLinks) emptyArray() else arrayOf(LinkOption.NOFOLLOW_LINKS)
        val path = file.toPath()
        val attributes = Files.readAttributes(path, BasicFileAttributes::class.java, *options)
        if (!attributes.isRegularFile) throw IOException("$file is not a regular file")
        val size = attributes.size()
        if (size > max) throw TooLargeException("$file: larger than $max bytes")
        return Files.newInputStream(path, *options).use { input ->
            val output = ByteArrayOutputStream(size.toInt())
            val chunk = ByteArray(8192)
            while (output.size() <= max) {
                val read = input.read(chunk)
                if (read < 0) break
                output.write(chunk, 0, read)
            }
            if (output.size() > max) throw TooLargeException("$file: larger than $max bytes")
            output.toByteArray()
        }
    }

    fun readText(file: File, max: Int, followLinks: Boolean = true): String = String(readBytes(file, max, followLinks), Charsets.UTF_8)

    fun cutUtf8(text: String, maxBytes: Int): String {
        if (text.length * 3L <= maxBytes) return text
        var bytes = 0
        var end = 0
        while (end < text.length) {
            val codePoint = text.codePointAt(end)
            val chars = Character.charCount(codePoint)
            val length =
                when {
                    Character.isSurrogate(text[end]) && chars == 1 -> 3
                    codePoint < 0x80 -> 1
                    codePoint < 0x800 -> 2
                    codePoint < 0x10000 -> 3
                    else -> 4
                }
            if (bytes + length > maxBytes) break
            bytes += length
            end += chars
        }
        return if (end == text.length) text else text.substring(0, end)
    }

    fun utf8Length(text: String): Long {
        var bytes = 0L
        var i = 0
        while (i < text.length) {
            val codePoint = text.codePointAt(i)
            val chars = Character.charCount(codePoint)
            bytes +=
                when {
                    Character.isSurrogate(text[i]) && chars == 1 -> 3
                    codePoint < 0x80 -> 1
                    codePoint < 0x800 -> 2
                    codePoint < 0x10000 -> 3
                    else -> 4
                }
            i += chars
        }
        return bytes
    }

    fun shownLine(text: String): String = cutChars(text, SHOWN_LINE_CHARS).replace('\n', ' ').replace('\r', ' ')

    fun shownMessage(text: String): String {
        val cut = cutChars(text, SHOWN_MESSAGE_CHARS)
        var newlines = 0
        for (i in cut.indices) {
            if (cut[i] == '\n' && ++newlines == SHOWN_MESSAGE_LINES) return cut.substring(0, i) + "…"
        }
        return cut
    }

    internal fun cutChars(text: String, max: Int): String {
        if (text.length <= max) return text
        var end = max - 1
        if (Character.isHighSurrogate(text[end - 1])) end--
        return text.substring(0, end) + "…"
    }
}
