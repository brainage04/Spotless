package io.github.brainage04.spotless.data

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.media.MediaMetadataRetriever
import android.util.LruCache
import io.github.brainage04.spotless.library.AtomicFiles
import io.github.brainage04.spotless.library.LibraryFormat
import io.github.brainage04.spotless.library.Limits
import io.github.brainage04.spotless.library.Track
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.security.MessageDigest
import java.util.Collections
import java.util.Locale
import kotlin.math.max

class CoverLoader(private val directory: File, private val keepJpeg: Boolean = true) {
    private val memory =
        object : LruCache<String, Bitmap>((Runtime.getRuntime().maxMemory() / 8).toInt()) {
            override fun sizeOf(key: String, value: Bitmap): Int = value.allocationByteCount
        }
    private val missing: MutableSet<String> = Collections.synchronizedSet(HashSet())
    private val locks = Array(16) { Any() }

    fun cached(track: Track, sizePx: Int): Bitmap? = memory.get(memoryKey(track, sizePx))

    fun load(root: File, track: Track, sizePx: Int): Bitmap? {
        val memoryKey = memoryKey(track, sizePx)
        memory.get(memoryKey)?.let {
            return it
        }
        val bitmap =
            if (keepJpeg) {
                val file = diskFile(root, track) ?: return null
                decodeSampled(file, sizePx) ?: return null
            } else {
                if (memoryKey in missing) return null
                val decoded = extract(File(root, track.path))?.let { square(it, sizePx) }
                if (decoded == null) {
                    missing += memoryKey
                    return null
                }
                decoded
            }
        memory.put(memoryKey, bitmap)
        return bitmap
    }

    fun diskFile(root: File, track: Track): File? {
        val key = diskKey(track)
        if (key in missing) return null
        val file = File(directory, "$key.jpg")
        val marker = File(directory, "$key.none")
        synchronized(locks[(key.hashCode() and 0x7fffffff) % locks.size]) {
            if (file.exists()) return file
            if (marker.exists()) {
                missing += key
                return null
            }
            val bytes = extract(File(root, track.path))
            val scaled = bytes?.let { scaleToJpeg(it) }
            try {
                if (scaled == null) {
                    directory.mkdirs()
                    marker.createNewFile()
                    missing += key
                    return null
                }
                AtomicFiles.write(file, scaled)
            } catch (_: IOException) {
                return null
            }
            return file
        }
    }

    private fun extract(audio: File): ByteArray? {
        val embedded =
            MediaMetadataRetriever().use { retriever ->
                try {
                    retriever.setDataSource(audio.absolutePath)
                    retriever.embeddedPicture
                } catch (_: RuntimeException) {
                    null
                }
            }
        if (embedded != null) return embedded.takeIf { it.size <= Limits.MAX_COVER_BYTES }
        val folder = audio.parentFile ?: return null
        for (name in LibraryFormat.COVER_FILE_NAMES) {
            val candidate = File(folder, name)
            if (!candidate.isFile) continue
            return try {
                Limits.readBytes(candidate, Limits.MAX_COVER_BYTES, followLinks = false)
            } catch (_: IOException) {
                null
            }
        }
        return null
    }

    private fun square(bytes: ByteArray, size: Int): Bitmap? {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
        if (bounds.outWidth !in 1..Limits.MAX_COVER_SIDE || bounds.outHeight !in 1..Limits.MAX_COVER_SIDE) return null
        val options = BitmapFactory.Options().apply { inSampleSize = sampleSize(bounds.outWidth, bounds.outHeight, DISK_SIZE) }
        return BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)?.let { decoded ->
            val side = minOf(decoded.width, decoded.height)
            val square = Bitmap.createBitmap(decoded, (decoded.width - side) / 2, (decoded.height - side) / 2, side, side)
            if (side > size) Bitmap.createScaledBitmap(square, size, size, true) else square
        }
    }

    private fun scaleToJpeg(bytes: ByteArray): ByteArray? {
        val target = square(bytes, DISK_SIZE) ?: return null
        return ByteArrayOutputStream().use { output ->
            target.compress(Bitmap.CompressFormat.JPEG, 88, output)
            output.toByteArray()
        }
    }

    private fun decodeSampled(file: File, sizePx: Int): Bitmap? {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(file.absolutePath, bounds)
        if (bounds.outWidth <= 0) return null
        val options = BitmapFactory.Options().apply { inSampleSize = sampleSize(bounds.outWidth, bounds.outHeight, sizePx) }
        val decoded = BitmapFactory.decodeFile(file.absolutePath, options) ?: return null
        return if (decoded.width > sizePx * 3 / 2) Bitmap.createScaledBitmap(decoded, sizePx, sizePx, true) else decoded
    }

    private fun sampleSize(width: Int, height: Int, target: Int): Int {
        var sample = 1
        while (max(width, height) / (sample * 2) >= target) sample *= 2
        return sample
    }

    /**
     * The memory cache's key: [cached] runs on the main thread for every cover a screen composes, so it is made without hashing (the disk
     * cache's file name, [diskKey], is worked out when a cover is loaded, off the main thread).
     */
    private fun memoryKey(track: Track, sizePx: Int) = "${track.path}\u0000${track.size}\u0000${track.modifiedMs}@$sizePx"

    private fun diskKey(track: Track): String {
        val digest =
            MessageDigest.getInstance("SHA-1").digest("${track.path}|${track.size}|${track.modifiedMs}".toByteArray(Charsets.UTF_8))
        return digest.joinToString("") { "%02x".format(Locale.ROOT, it) }
    }

    companion object {
        const val DISK_SIZE = 600
    }
}
