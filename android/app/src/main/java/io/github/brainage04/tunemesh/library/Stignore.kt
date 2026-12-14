package io.github.brainage04.tunemesh.library

import java.io.ByteArrayOutputStream
import java.io.File
import java.nio.file.NoSuchFileException

object Stignore {
    const val FILE_NAME = ".stignore"
    private const val HEADER = "// TuneMesh"

    val RULES = listOf("(?d).~tunemesh-*")

    fun ensure(root: File): Boolean {
        val file = File(root, FILE_NAME)
        val text = withRules(read(file)) ?: return false
        AtomicFiles.write(file, text)
        return true
    }

    fun withRules(existing: ByteArray?): ByteArray? {
        val missing = LinkedHashSet(RULES)
        if (existing != null) {
            var start = 0
            for (i in 0..existing.size) {
                if (i < existing.size && existing[i] != '\n'.code.toByte()) continue
                if (missing.any { contains(existing, start, i, it) }) {
                    missing -= LibraryFormat.trimWhiteSpace(String(existing, start, i - start, Charsets.UTF_8))
                }
                start = i + 1
            }
        }
        if (missing.isEmpty()) return null
        val text = ByteArrayOutputStream((existing?.size ?: 0) + HEADER.length + missing.sumOf { it.length + 1 } + 2)
        if (existing == null) {
            text.write("$HEADER\n".toByteArray(Charsets.UTF_8))
        } else {
            text.write(existing)
            if (existing.isNotEmpty() && existing.last() != '\n'.code.toByte()) text.write('\n'.code)
        }
        missing.forEach { text.write("$it\n".toByteArray(Charsets.UTF_8)) }
        return text.toByteArray()
    }

    private fun contains(bytes: ByteArray, from: Int, to: Int, rule: String): Boolean {
        val last = to - rule.length
        var at = from
        while (at <= last) {
            var i = 0
            while (i < rule.length && bytes[at + i] == rule[i].code.toByte()) i++
            if (i == rule.length) return true
            at++
        }
        return false
    }

    private fun read(file: File): ByteArray? =
        try {
            Limits.readBytes(file, Limits.MAX_STIGNORE_BYTES, followLinks = false)
        } catch (_: NoSuchFileException) {
            null
        }
}
