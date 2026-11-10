package io.github.brainage04.tunemesh

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Shader
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.Locale
import kotlin.random.Random

/**
 * THROWAWAY (stall measurement): a typical library. 100 artists x 4 albums = 400 albums, 5,000 tracks (12 or 13 per album), a real
 * 600 x 600 cover.jpg per album, 20 playlists of 25..500 entries, Liked Songs with 300 entries, 30 requests with ordinary statuses and a
 * fresh worker.json.
 */
class TypicalLibrary(private val root: File) {
    private val random = Random(7)
    private val trackPaths = ArrayList<String>()

    fun generate() {
        root.deleteRecursively()
        root.mkdirs()
        var album = 0
        for (artist in 1..100) {
            val artistName = "Artist %03d".format(Locale.ROOT, artist)
            repeat(4) {
                album++
                val albumName = "Record %03d".format(Locale.ROOT, album)
                val dir = "$artistName/$albumName"
                val count = if (album <= 200) 13 else 12
                for (t in 1..count) {
                    val title = "Song $t of $albumName by $artistName"
                    val path = "$dir/%02d %s.mp3".format(Locale.ROOT, t, title)
                    write(path, HostileLibrary.mp3(title = title, artist = artistName, album = albumName, track = t))
                    trackPaths += path
                }
                write("$dir/cover.jpg", cover(album))
            }
        }
        playlists()
        downloads()
    }

    private fun playlists() {
        for (p in 0 until 20) {
            val size = if (p == 0) 500 else 25 + random.nextInt(476)
            val text = buildString {
                append("#EXTM3U\n")
                repeat(size) { append("../").append(trackPaths[random.nextInt(trackPaths.size)]).append('\n') }
            }
            write("Playlists/Mix %02d.m3u8".format(Locale.ROOT, p), text.toByteArray())
        }
        val liked = buildString {
            append("#EXTM3U\n")
            trackPaths.shuffled(random).take(300).forEach { append("../").append(it).append('\n') }
        }
        write("Playlists/Liked Songs.m3u8", liked.toByteArray())
    }

    private fun downloads() {
        for (i in 0 until 30) {
            val id = "${1_760_000_000_000L + i * 3_600_000L}-%08x".format(Locale.ROOT, i)
            val input = "https://music.youtube.com/playlist?list=OLAK5uy_typical$i"
            write(
                ".tunemesh/requests/$id.json",
                """{"version":1,"id":"$id","input":"$input","playlist":null,"playlistFromSource":true,"requestedBy":"phone","requestedAt":"2026-10-20T00:00:00Z"}"""
                    .toByteArray(),
            )
            val tracks = (1..10).joinToString(",") { "\"Artist %03d/Record %03d/%02d Song.mp3\"".format(Locale.ROOT, i + 1, i + 1, it) }
            val state = if (i < 27) "done" else if (i == 27) "failed" else "downloading"
            val warnings = if (i % 5 == 0) """["Track 3: no lyrics found","Track 7: cover art replaced"]""" else "[]"
            write(
                ".tunemesh/status/$id.json",
                """{"version":1,"id":"$id","input":"$input","state":"$state","title":"Album number $i","progress":${if (state == "downloading") "0.4" else "null"},"message":"Downloaded 10 of 10 items","tracks":[$tracks],"updatedAt":"2026-10-20T00:10:00Z","itemsDone":10,"itemsTotal":10,"failures":[],"warnings":$warnings}"""
                    .toByteArray(),
            )
        }
        write(
            ".tunemesh/worker.json",
            """{"version":1,"device":"thomas-server","heartbeatAt":"2026-10-20T00:00:00Z"}""".toByteArray(),
        )
    }

    private fun cover(seed: Int): ByteArray {
        val bitmap = Bitmap.createBitmap(600, 600, Bitmap.Config.ARGB_8888)
        val paint = Paint()
        val r = Random(seed)
        paint.shader = LinearGradient(0f, 0f, 600f, 600f, 0xFF000000.toInt() or r.nextInt(0xFFFFFF), 0xFF000000.toInt() or r.nextInt(0xFFFFFF), Shader.TileMode.CLAMP)
        Canvas(bitmap).drawRect(0f, 0f, 600f, 600f, paint)
        return ByteArrayOutputStream().use { out ->
            bitmap.compress(Bitmap.CompressFormat.JPEG, 90, out)
            bitmap.recycle()
            out.toByteArray()
        }
    }

    private fun write(path: String, bytes: ByteArray) {
        val file = File(root, path)
        file.parentFile!!.mkdirs()
        file.writeBytes(bytes)
    }
}
