package io.github.brainage04.tunemesh

import android.app.Application
import android.util.Log
import java.io.File

/**
 * THROWAWAY (phone benchmark): when `adb shell touch <external files dir>/generate-typical` (or `-hostile`) exists, the `.bench` app
 * generates that library in its own storage (`files/bench-library`) on a background thread instead of starting, then writes
 * `generated-<profile>` next to the request.
 */
object BenchGenerator {
    @JvmStatic
    fun maybeGenerate(app: Application): Boolean {
        val external = app.getExternalFilesDir(null) ?: return false
        val profile = listOf("typical", "hostile").firstOrNull { File(external, "generate-$it").isFile } ?: return false
        val root = File(app.filesDir, "bench-library")
        Thread(
                {
                    val start = System.currentTimeMillis()
                    try {
                        File(app.filesDir, "tag-cache.json").delete()
                        File(app.cacheDir, "covers").deleteRecursively()
                        if (profile == "typical") TypicalLibrary(root).generate()
                        else HostileLibrary(root, HostileLibrary.Scale.FULL).generate()
                        File(external, "generated-$profile").writeText("${System.currentTimeMillis() - start} ms\n")
                    } catch (error: Throwable) {
                        Log.e("BenchGenerator", "generation failed", error)
                        File(external, "failed-$profile").writeText(error.toString())
                    } finally {
                        File(external, "generate-$profile").delete()
                    }
                },
                "bench-generator",
            )
            .start()
        return true
    }
}
