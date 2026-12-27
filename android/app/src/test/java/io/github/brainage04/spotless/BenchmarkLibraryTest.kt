package io.github.brainage04.spotless

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class BenchmarkLibraryTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun changingScalePreservesUnrelatedFiles() {
        val root = File(folder.root, "library")
        val track = File(root, "track.mp3")
        ensureBenchmarkLibrary(root, small = true) { track.writeText("generated") }
        val song = File(root, "mine.mp3").apply { writeText("mine") }
        ensureBenchmarkLibrary(root, small = true) { track.writeText("replaced") }
        assertEquals("generated", track.readText())
        try {
            assertThrows(IllegalStateException::class.java) { ensureBenchmarkLibrary(root, small = false) { track.writeText("full") } }
        } finally {
            assertEquals("mine", song.readText())
        }
    }
}
