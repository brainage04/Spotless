package android.graphics

import java.io.File
import java.io.OutputStream
import org.jetbrains.skia.Bitmap as Pixels
import org.jetbrains.skia.Canvas
import org.jetbrains.skia.Codec
import org.jetbrains.skia.Data
import org.jetbrains.skia.EncodedImageFormat
import org.jetbrains.skia.Image
import org.jetbrains.skia.Rect
import org.jetbrains.skia.SamplingMode

/**
 * The pixels are outside Java's heap, where the garbage collector does not see how much they take. So a picture is freed once it was
 * scaled, cut or compressed: `CoverLoader` uses none after that.
 */
class Bitmap(val pixels: Pixels) {
    val width
        get() = pixels.width

    val height
        get() = pixels.height

    val allocationByteCount
        get() = pixels.computeByteSize()

    fun compress(format: CompressFormat, quality: Int, output: OutputStream) {
        val data = pixels.use { Image.makeFromBitmap(it) }.use { it.encodeToData(format.skia, quality) }
        checkNotNull(data) { "Skia cannot encode $format" }.use { output.write(it.bytes) }
    }

    enum class CompressFormat(val skia: EncodedImageFormat) {
        JPEG(EncodedImageFormat.JPEG)
    }

    companion object {
        fun createBitmap(source: Bitmap, x: Int, y: Int, width: Int, height: Int): Bitmap =
            draw(source, Rect.makeXYWH(x.toFloat(), y.toFloat(), width.toFloat(), height.toFloat()), width, height)

        @Suppress("UNUSED_PARAMETER") // The Skia adapter always filters scaled images.
        fun createScaledBitmap(source: Bitmap, width: Int, height: Int, filter: Boolean): Bitmap =
            draw(source, Rect.makeWH(source.width.toFloat(), source.height.toFloat()), width, height)

        private fun draw(source: Bitmap, part: Rect, width: Int, height: Int): Bitmap {
            if (part.left == 0f && part.top == 0f && width == source.width && height == source.height) return source
            val target = Pixels()
            check(target.allocN32Pixels(width, height)) { "no memory for a $width x $height picture" }
            source.pixels.use { Image.makeFromBitmap(it.setImmutable()) }.use { image ->
                Canvas(target).use {
                    it.drawImageRect(image, part, Rect.makeWH(width.toFloat(), height.toFloat()), SamplingMode.MITCHELL, null, true)
                }
            }
            return Bitmap(target.setImmutable())
        }
    }
}

object BitmapFactory {
    class Options {
        var inJustDecodeBounds = false
        var inSampleSize = 1
        var outWidth = 0
        var outHeight = 0
    }

    fun decodeFile(path: String, options: Options): Bitmap? = File(path).readBytes().let { decodeByteArray(it, 0, it.size, options) }

    fun decodeByteArray(bytes: ByteArray, offset: Int, length: Int, options: Options): Bitmap? =
        Data.makeFromBytes(bytes, offset, length).use { data ->
            val codec =
                try {
                    Codec.makeFromData(data)
                } catch (_: IllegalArgumentException) {
                    return null
                }
            codec.use {
                if (options.inJustDecodeBounds) {
                    options.outWidth = it.width
                    options.outHeight = it.height
                    return null
                }
                val whole = Bitmap(it.readPixels())
                Bitmap.createScaledBitmap(
                    whole,
                    (whole.width / options.inSampleSize).coerceAtLeast(1),
                    (whole.height / options.inSampleSize).coerceAtLeast(1),
                    true,
                )
            }
        }
}
