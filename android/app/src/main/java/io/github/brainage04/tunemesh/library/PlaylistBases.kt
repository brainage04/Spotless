package io.github.brainage04.tunemesh.library

import java.io.File
import java.io.IOException
import java.security.MessageDigest

class PlaylistBases(private val directory: File) {
    private fun baseFile(fileName: String) = File(directory, fileName)

    private fun writtenFile(fileName: String) = File(directory, "$fileName$WRITTEN")

    fun read(fileName: String, root: String): PlaylistEntries? {
        val file = baseFile(fileName)
        if (!file.isFile) return null
        val entries = PlaylistEntries.Builder(root, keepExtinf = true)
        return try {
            file.inputStream().use { input -> M3u8.read(input, root, keepExtinf = true) { entries.add(it) } }
            entries.build()
        } catch (_: IOException) {
            null
        }
    }

    fun beforeEdit(fileName: String, reread: PlaylistEntries, digest: ByteArray) {
        val written = writtenFile(fileName)
        if (written.isFile && written.readBytes().contentEquals(digest)) return
        set(fileName, reread)
    }

    fun written(fileName: String, bytes: ByteArray) {
        AtomicFiles.write(writtenFile(fileName), sha256(bytes))
    }

    fun set(fileName: String, entries: PlaylistEntries) {
        val text =
            try {
                M3u8.write(entries) { null }
            } catch (_: PlaylistTooLargeException) {
                baseFile(fileName).delete()
                return
            }
        AtomicFiles.write(baseFile(fileName), text)
    }

    fun merged(fileName: String, bytes: ByteArray) {
        AtomicFiles.write(baseFile(fileName), bytes)
        written(fileName, bytes)
    }

    fun rename(from: String, to: String) {
        if (from == to) return
        for ((source, target) in listOf(baseFile(from) to baseFile(to), writtenFile(from) to writtenFile(to))) {
            if (!source.isFile || !source.renameTo(target)) {
                source.delete()
                target.delete()
            }
        }
    }

    fun delete(fileName: String) {
        baseFile(fileName).delete()
        writtenFile(fileName).delete()
    }

    companion object {
        private const val WRITTEN = ".written"

        fun sha256(bytes: ByteArray): ByteArray = MessageDigest.getInstance("SHA-256").digest(bytes)
    }
}
