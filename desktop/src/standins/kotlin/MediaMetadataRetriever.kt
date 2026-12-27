@file:Suppress("PackageDirectoryMismatch")

package android.media

import io.github.brainage04.spotless.playback.SpotlessCore

/** Reads tags and covers with the desktop app's reader. */
class MediaMetadataRetriever : AutoCloseable {
    private lateinit var path: String
    private val tags by lazy { SpotlessCore.tags(path) }

    val embeddedPicture: ByteArray?
        get() = SpotlessCore.cover(path)

    fun setDataSource(path: String) {
        this.path = path
    }

    fun extractMetadata(key: Int): String? =
        when (key) {
            METADATA_KEY_TITLE -> tags.title
            METADATA_KEY_ARTIST -> tags.artist
            METADATA_KEY_ALBUM -> tags.album
            METADATA_KEY_ALBUMARTIST -> tags.albumArtist
            METADATA_KEY_CD_TRACK_NUMBER -> tags.trackNumber?.toString()
            METADATA_KEY_DISC_NUMBER -> tags.discNumber?.toString()
            METADATA_KEY_DURATION -> tags.durationMs.toString()
            else -> error("metadata key $key")
        }

    override fun close() = Unit

    companion object {
        const val METADATA_KEY_CD_TRACK_NUMBER = 0
        const val METADATA_KEY_ALBUM = 1
        const val METADATA_KEY_ARTIST = 2
        const val METADATA_KEY_TITLE = 7
        const val METADATA_KEY_DURATION = 9
        const val METADATA_KEY_ALBUMARTIST = 13
        const val METADATA_KEY_DISC_NUMBER = 14
    }
}
