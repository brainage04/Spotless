package io.github.brainage04.tunemesh.library

import java.io.File
import java.io.IOException
import java.time.Duration
import java.time.Instant
import java.time.OffsetDateTime
import java.time.format.DateTimeParseException
import java.time.temporal.ChronoUnit
import kotlinx.serialization.KSerializer
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.SerializationException
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.builtins.serializer
import kotlinx.serialization.descriptors.SerialDescriptor
import kotlinx.serialization.encoding.CompositeDecoder
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder
import kotlinx.serialization.json.Json
import kotlinx.serialization.serializer

@Serializable
data class DownloadRequest(
    val version: Long = 1,
    val id: String,
    val input: String,
    val playlist: String? = null,
    val playlistFromSource: Boolean = false,
    val requestedBy: String = "",
    val requestedAt: String = "",
)

@Serializable
data class DownloadStatus(
    val version: Long = 1,
    val id: String,
    val input: String = "",
    val state: String,
    val title: String? = null,
    val progress: Double? = null,
    val message: String? = null,
    @SerialName("tracks") @Serializable(with = CountSerializer::class) val trackCount: Int = 0,
    val itemsDone: Long? = null,
    val itemsTotal: Long? = null,
    @Serializable(with = FailuresSerializer::class) val failures: List<DownloadFailure> = emptyList(),
    @Serializable(with = WarningsSerializer::class) val warnings: List<String> = emptyList(),
) {
    companion object {
        val STATES = setOf("queued", "downloading", "done", "failed", "cancelled")
        val FINAL_STATES = setOf("done", "failed", "cancelled")
    }
}

@Serializable
data class DownloadFailure(
    val item: String = "",
    val error: String = "",
)

object CountSerializer : KSerializer<Int> {
    private val list = ListSerializer(String.serializer())
    override val descriptor: SerialDescriptor = list.descriptor

    override fun deserialize(decoder: Decoder): Int {
        var count = 0
        val structure = decoder.beginStructure(descriptor)
        while (true) {
            val index = structure.decodeElementIndex(descriptor)
            if (index == CompositeDecoder.DECODE_DONE) break
            structure.decodeStringElement(descriptor, index)
            if (count < Limits.MAX_STATUS_TRACKS) count++
        }
        structure.endStructure(descriptor)
        return count
    }

    override fun serialize(encoder: Encoder, value: Int): Unit = throw SerializationException("a status track count is read only")
}

open class CappedListSerializer<T>(private val element: KSerializer<T>, private val max: Int) : KSerializer<List<T>> {
    private val list = ListSerializer(element)
    override val descriptor: SerialDescriptor = list.descriptor

    override fun deserialize(decoder: Decoder): List<T> {
        val kept = ArrayList<T>()
        val structure = decoder.beginStructure(descriptor)
        while (true) {
            val index = structure.decodeElementIndex(descriptor)
            if (index == CompositeDecoder.DECODE_DONE) break
            val value = structure.decodeSerializableElement(descriptor, index, element)
            if (kept.size < max) kept += value
        }
        structure.endStructure(descriptor)
        return kept
    }

    override fun serialize(encoder: Encoder, value: List<T>) = list.serialize(encoder, value)
}

object FailuresSerializer : CappedListSerializer<DownloadFailure>(serializer(), Limits.MAX_STATUS_FAILURES)

object WarningsSerializer : CappedListSerializer<String>(String.serializer(), Limits.MAX_STATUS_WARNINGS)

data class DownloadItem(
    val id: String,
    val hasRequest: Boolean,
    val state: String?,
    val progress: Double?,
    val itemsDone: Long?,
    val itemsTotal: Long?,
    val trackCount: Int,
    val playlist: String?,
    val playlistFromSource: Boolean,
    val shown: ShownDownload,
) {
    val isFinal: Boolean
        get() = state in DownloadStatus.FINAL_STATES

    val canCancel: Boolean
        get() = hasRequest && !isFinal

    val sortKey: Long
        get() = DownloadStore.sortKey(id)

    companion object {
        fun of(id: String, request: DownloadRequest?, status: DownloadStatus?): DownloadItem =
            DownloadItem(
                id = id,
                hasRequest = request != null,
                state = status?.state,
                progress = status?.progress,
                itemsDone = status?.itemsDone,
                itemsTotal = status?.itemsTotal,
                trackCount = status?.trackCount ?: 0,
                playlist = request?.playlist?.let(Limits::shownLine),
                playlistFromSource = request?.playlistFromSource == true,
                shown = ShownDownload.of(request?.input ?: status?.input.orEmpty(), status),
            )
    }
}

data class ShownDownload(
    val input: String,
    val title: String?,
    val message: String?,
    val failedCount: Int,
    val warningCount: Int,
    val lines: List<String>,
) {
    companion object {
        const val PREVIEW_CHARS = 8 * 80
        const val LINE_PREVIEW_CHARS = 4 * 80

        fun of(input: String, status: DownloadStatus?): ShownDownload {
            val message = status?.message?.takeIf { it.isNotBlank() }
            val failures = status?.failures.orEmpty()
            val warnings = status?.warnings.orEmpty().filterNot { message != null && it.isNotEmpty() && message.contains(it) }
            val lines = ArrayList<String>(minOf(failures.size + warnings.size, Limits.SHOWN_LIST_ROWS))
            fun row(text: String) = Limits.cutChars(Limits.shownMessage(text), LINE_PREVIEW_CHARS)
            for (failure in failures) {
                if (lines.size == Limits.SHOWN_LIST_ROWS) break
                lines += row(listOf(failure.item, failure.error).filter { it.isNotBlank() }.joinToString(": "))
            }
            for (warning in warnings) {
                if (lines.size == Limits.SHOWN_LIST_ROWS) break
                lines += row(warning)
            }
            return ShownDownload(
                input = Limits.shownLine(input),
                title = status?.title?.let(Limits::shownLine),
                message = message?.let { Limits.cutChars(Limits.shownMessage(it), PREVIEW_CHARS) },
                failedCount = failures.size,
                warningCount = warnings.size,
                lines = lines,
            )
        }
    }
}

data class DownloadList(val items: List<DownloadItem>, val older: Int) {
    companion object {
        val EMPTY = DownloadList(emptyList(), 0)
    }
}

@Serializable
data class WorkerInfo(
    val version: Long = 1,
    val device: String,
    val heartbeatAt: String,
)

sealed interface Downloader {
    data class Active(val device: String) : Downloader

    data object None : Downloader

    val description: String
        get() =
            when (this) {
                is Active -> "Downloads are handled by ${Limits.shownLine(device)}"
                None -> "No device is downloading right now"
            }

    companion object {
        val FRESH: Duration = Duration.ofMinutes(3)

        fun of(info: WorkerInfo?, now: Instant = Instant.now()): Downloader {
            val heartbeat =
                info?.heartbeatAt?.let {
                    try {
                        OffsetDateTime.parse(it).toInstant()
                    } catch (_: DateTimeParseException) {
                        null
                    }
                } ?: return None
            val device = info.device.trim()
            if (device.isEmpty()) return None
            val age = Duration.between(heartbeat, now).abs()
            return if (age < FRESH) Active(device) else None
        }
    }
}

class DownloadStore(private val root: File) {
    private val requests
        get() = File(root, "${LibraryFormat.STATE_DIR}/requests")

    private val statuses
        get() = File(root, "${LibraryFormat.STATE_DIR}/status")

    private val workerFile
        get() = File(root, "${LibraryFormat.STATE_DIR}/worker.json")

    fun submit(
        input: String,
        playlist: String?,
        playlistFromSource: Boolean,
        requestedBy: String,
        now: Instant = Instant.now(),
    ): DownloadRequest {
        val trimmed = checkedInput(input)
        val request = newRequest(trimmed, playlist?.trim()?.takeIf { it.isNotEmpty() }, playlistFromSource, requestedBy, now)
        AtomicFiles.write(File(requests, "${request.id}.json"), encode(request))
        return request
    }

    fun submitAll(
        text: String,
        playlist: String?,
        saveAsPlaylists: Boolean,
        requestedBy: String,
        now: Instant = Instant.now(),
    ): List<DownloadRequest> {
        val lines = DownloadInputs.lines(text)
        require(lines.isNotEmpty()) { "Enter a link or search text" }
        lines.forEach(::checkedInput)
        return lines.mapIndexed { index, line ->
            submit(
                line,
                playlist,
                DownloadInputs.playlistFromSource(line, playlist, saveAsPlaylists),
                requestedBy,
                now.plusMillis(index.toLong()),
            )
        }
    }

    fun list(): DownloadList {
        val requestIds = jsonIds(requests)
        val statusIds = jsonIds(statuses)
        val all = (requestIds + statusIds).sortedWith(compareByDescending<String> { sortKey(it) }.thenByDescending { it })
        val newest = all.take(Limits.MAX_DOWNLOADS_READ)
        val items = newest.mapNotNull { id ->
            val request = if (id in requestIds) read(File(requests, "$id.json"), ::parseRequest) else null
            val status = if (id in statusIds) read(File(statuses, "$id.json"), ::parseStatus) else null
            if (request == null && status == null) null else DownloadItem.of(id, request, status)
        }
        return DownloadList(items, all.size - newest.size)
    }

    fun worker(): WorkerInfo? {
        val file = workerFile
        if (!file.isFile) return null
        return read(file, ::parseWorker)
    }

    fun cancel(id: String) {
        File(requests, "$id.json").delete()
    }

    fun clearFinished() {
        val requestIds = jsonIds(requests)
        for (id in jsonIds(statuses)) {
            if (id in requestIds) continue
            val file = File(statuses, "$id.json")
            if (read(file, ::parseState) in DownloadStatus.FINAL_STATES) file.delete()
        }
    }

    private fun jsonIds(directory: File): Set<String> =
        directory
            .list()
            ?.filterTo(HashSet()) { name ->
                name.endsWith(".json") && !LibraryFormat.isHidden(name) && !LibraryFormat.isConflictCopy(name)
            }
            ?.mapTo(HashSet()) { it.removeSuffix(".json") }
            .orEmpty()

    private fun <T> read(file: File, parse: (String) -> T?): T? =
        try {
            parse(Limits.readText(file, Limits.MAX_JSON_BYTES))
        } catch (_: IOException) {
            null
        }

    @Suppress("TooManyFunctions") // one parser and one bounded projection per synced format, kept together
    companion object {
        private const val KIB = 1024

        const val MAX_U32 = (1L shl 32) - 1

        private val json = Json { ignoreUnknownKeys = true }
        private val prettyJson = Json {
            prettyPrint = true
            prettyPrintIndent = "  "
            encodeDefaults = true
            explicitNulls = true
        }

        fun parseRequest(text: String): DownloadRequest? = decodeOrNull {
            json.decodeFromString<DownloadRequest>(text).takeIf { it.version in 0..MAX_U32 }?.let(::bounded)
        }

        fun parseStatus(text: String): DownloadStatus? = decodeOrNull {
            json.decodeFromString<DownloadStatus>(text).takeIf(::isValid)?.let(::bounded)
        }

        private fun isValid(status: DownloadStatus): Boolean =
            status.state in DownloadStatus.STATES &&
                status.version in 0..MAX_U32 &&
                (status.itemsDone ?: 0) in 0..MAX_U32 &&
                (status.itemsTotal ?: 0) in 0..MAX_U32

        private fun parseState(text: String): String? = decodeOrNull { json.decodeFromString<StatusState>(text).state }

        @Serializable private data class StatusState(val state: String)

        fun parseWorker(text: String): WorkerInfo? = decodeOrNull {
            json.decodeFromString<WorkerInfo>(text).takeIf { it.version in 0..MAX_U32 }?.let(::bounded)
        }

        fun checkedInput(input: String): String {
            val trimmed = input.trim()
            require(trimmed.isNotEmpty()) { "Enter a link or search text" }
            require(Limits.utf8Length(trimmed) <= Limits.MAX_REQUEST_INPUT_BYTES) {
                "Too long to request: at most ${Limits.MAX_REQUEST_INPUT_BYTES / KIB} KiB per line"
            }
            return trimmed
        }

        private inline fun <T> decodeOrNull(decode: () -> T): T? =
            try {
                decode()
            } catch (_: IllegalArgumentException) {
                null
            }

        fun sortKey(id: String): Long = id.substringBefore('-').toLongOrNull() ?: 0L

        fun bounded(request: DownloadRequest): DownloadRequest =
            request.copy(
                id = Limits.cutUtf8(request.id, Limits.MAX_DOWNLOAD_ID_BYTES),
                input = Limits.cutUtf8(request.input, Limits.MAX_REQUEST_INPUT_BYTES),
                playlist = request.playlist?.let { Limits.cutUtf8(it, Limits.MAX_REQUEST_PLAYLIST_BYTES) },
                requestedBy = Limits.cutUtf8(request.requestedBy, Limits.MAX_DEVICE_NAME_BYTES),
                requestedAt = Limits.cutUtf8(request.requestedAt, Limits.MAX_TIMESTAMP_BYTES),
            )

        fun bounded(status: DownloadStatus): DownloadStatus {
            fun text(value: String) = Limits.cutUtf8(value, Limits.MAX_STATUS_TEXT_BYTES)
            return status.copy(
                id = Limits.cutUtf8(status.id, Limits.MAX_DOWNLOAD_ID_BYTES),
                input = Limits.cutUtf8(status.input, Limits.MAX_REQUEST_INPUT_BYTES),
                state = text(status.state),
                title = status.title?.let(::text),
                message = status.message?.let { Limits.cutUtf8(it, Limits.MAX_STATUS_MESSAGE_BYTES) },
                trackCount = status.trackCount.coerceIn(0, Limits.MAX_STATUS_TRACKS),
                failures = status.failures.take(Limits.MAX_STATUS_FAILURES).map { DownloadFailure(text(it.item), text(it.error)) },
                warnings = status.warnings.take(Limits.MAX_STATUS_WARNINGS).map(::text),
            )
        }

        fun bounded(info: WorkerInfo): WorkerInfo =
            info.copy(
                device = Limits.cutUtf8(info.device, Limits.MAX_DEVICE_NAME_BYTES),
                heartbeatAt = Limits.cutUtf8(info.heartbeatAt, Limits.MAX_TIMESTAMP_BYTES),
            )

        fun newId(now: Instant): String = "${now.toEpochMilli()}-${AtomicFiles.randomHex(8)}"

        fun newRequest(input: String, playlist: String?, playlistFromSource: Boolean, requestedBy: String, now: Instant) =
            DownloadRequest(
                id = newId(now),
                input = input,
                playlist = playlist,
                playlistFromSource = playlistFromSource && playlist == null,
                requestedBy = requestedBy,
                requestedAt = now.truncatedTo(ChronoUnit.SECONDS).toString(),
            )

        fun encode(request: DownloadRequest): String = prettyJson.encodeToString(request) + "\n"

        fun deviceSlug(name: String): String =
            name.lowercase().replace("'", "").replace("\u2019", "").replace(Regex("[^a-z0-9]+"), "-").trim('-').ifEmpty { "android" }
    }
}
