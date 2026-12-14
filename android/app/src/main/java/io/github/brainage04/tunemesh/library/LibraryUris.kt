package io.github.brainage04.tunemesh.library

import java.io.File
import java.net.URI

object LibraryUris {
    fun isLibraryFile(uri: String, root: File): Boolean = libraryPath(uri, root) != null

    fun libraryPath(uri: String, root: File): String? {
        val parsed = runCatching { URI(uri) }.getOrNull() ?: return null
        if (!parsed.scheme.equals("file", ignoreCase = true) || parsed.rawAuthority != null) return null
        val path = parsed.path ?: return null
        return relativeTrackPath(File(path), root)
    }

    fun resolvePath(path: String, root: File): String? {
        if (path.isEmpty() || path.startsWith("/") || path.contains('\u0000')) return null
        return relativeTrackPath(File(root, path), root)
    }

    private fun relativeTrackPath(file: File, root: File): String? =
        try {
            val base = root.canonicalFile
            val canonical = file.canonicalFile
            if (!canonical.path.startsWith(base.path + File.separator)) {
                null
            } else {
                canonical.relativeTo(base).invariantSeparatorsPath.takeIf(LibraryFormat::isAudioPath)
            }
        } catch (_: Exception) {
            null
        }
}
