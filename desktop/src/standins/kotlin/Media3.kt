@file:Suppress("PackageDirectoryMismatch")

package androidx.media3.common

class MediaMetadata(val title: CharSequence?, val artist: CharSequence?, val albumTitle: CharSequence?)

/** A queue entry; [mediaId] is its library path. */
class MediaItem(val mediaId: String, val mediaMetadata: MediaMetadata)

object Player {
    const val REPEAT_MODE_OFF = 0
    const val REPEAT_MODE_ONE = 1
    const val REPEAT_MODE_ALL = 2
}
