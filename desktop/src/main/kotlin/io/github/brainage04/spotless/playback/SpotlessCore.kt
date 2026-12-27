package io.github.brainage04.spotless.playback

import java.lang.foreign.Arena
import java.lang.foreign.FunctionDescriptor
import java.lang.foreign.Linker
import java.lang.foreign.MemoryLayout
import java.lang.foreign.MemorySegment
import java.lang.foreign.SymbolLookup
import java.lang.foreign.ValueLayout.ADDRESS
import java.lang.foreign.ValueLayout.JAVA_LONG
import java.lang.invoke.MethodHandle
import java.lang.invoke.MethodHandles
import java.lang.invoke.MethodType
import java.nio.file.Path
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

/** What the window asks of the Rust player (`Command` in `linux/crates/spotless-embed/src/lib.rs`). */
@Serializable
sealed interface CoreCommand {
    @Serializable @SerialName("library") data class Library(val path: String) : CoreCommand

    @Serializable @SerialName("volume") data class Volume(val value: Float) : CoreCommand

    @Serializable
    @SerialName("play")
    data class Play(val name: String, val paths: List<String>, val start: Int, val shuffle: Boolean?) : CoreCommand

    @Serializable @SerialName("playNext") data class PlayNext(val paths: List<String>) : CoreCommand

    @Serializable @SerialName("addToQueue") data class AddToQueue(val paths: List<String>) : CoreCommand

    @Serializable @SerialName("toggle") data object Toggle : CoreCommand

    @Serializable @SerialName("next") data object Next : CoreCommand

    @Serializable @SerialName("previous") data object Previous : CoreCommand

    @Serializable @SerialName("seek") data class Seek(val seconds: Double) : CoreCommand

    @Serializable @SerialName("jumpTo") data class JumpTo(val index: Int) : CoreCommand

    @Serializable @SerialName("removeAt") data class RemoveAt(val index: Int) : CoreCommand

    @Serializable @SerialName("removePath") data class RemovePath(val path: String) : CoreCommand

    @Serializable @SerialName("move") data class Move(val from: Int, val to: Int) : CoreCommand

    @Serializable @SerialName("cycleRepeat") data object CycleRepeat : CoreCommand

    @Serializable @SerialName("toggleShuffle") data object ToggleShuffle : CoreCommand
}

/** What the Rust player reports (`Event` in `linux/crates/spotless-embed/src/app.rs`). */
@Serializable
sealed interface CoreEvent {
    @Serializable
    @SerialName("state")
    data class State(
        /** Null when it did not change. */
        val queue: List<String>?,
        val current: Int?,
        val playing: Boolean,
        val volume: Float,
        val durationMs: Long,
        val shuffle: Boolean,
        val repeat: Repeat,
    ) : CoreEvent

    @Serializable @SerialName("raise") data object Raise : CoreEvent

    @Serializable @SerialName("closeWindow") data object CloseWindow : CoreEvent
}

@Serializable
enum class Repeat {
    Off,
    All,
    One,
}

@Serializable
data class CoreTags(
    val title: String?,
    val artist: String?,
    val album: String?,
    val albumArtist: String?,
    val trackNumber: Int?,
    val discNumber: Int?,
    val durationMs: Long,
)

/** `libspotless_embed.so` in this process: the GTK app's player, media keys and tag reader, and a tray icon. */
object SpotlessCore {
    private val linker = Linker.nativeLinker()
    private val library =
        SymbolLookup.libraryLookup(Path.of(System.getProperty("compose.application.resources.dir"), "libspotless_embed.so"), Arena.global())

    private val start = function("spotless_start", FunctionDescriptor.ofVoid(ADDRESS, ADDRESS, ADDRESS))
    private val send = function("spotless_send", FunctionDescriptor.ofVoid(ADDRESS))
    private val stop = function("spotless_stop", FunctionDescriptor.ofVoid())
    private val exit = function("spotless_exit", FunctionDescriptor.ofVoid())
    private val tags = function("spotless_tags", FunctionDescriptor.of(ADDRESS, ADDRESS))
    private val freeText = function("spotless_free_text", FunctionDescriptor.ofVoid(ADDRESS))
    private val cover = function("spotless_cover", FunctionDescriptor.of(ADDRESS, ADDRESS, ADDRESS))
    private val freeCover = function("spotless_free_cover", FunctionDescriptor.ofVoid(ADDRESS, JAVA_LONG))

    private val commands = Json { classDiscriminator = "command" }
    private val events = Json { classDiscriminator = "event" }

    private var eventListener: (CoreEvent) -> Unit = {}
    private var positionListener: (Long) -> Unit = {}

    private fun function(name: String, descriptor: FunctionDescriptor): MethodHandle =
        linker.downcallHandle(library.findOrThrow(name), descriptor)

    private fun callback(name: String, argument: Class<*>, layout: MemoryLayout): MemorySegment {
        val type = MethodType.methodType(Void.TYPE, argument)
        val method = MethodHandles.lookup().findStatic(SpotlessCore::class.java, name, type)
        return linker.upcallStub(method, FunctionDescriptor.ofVoid(layout), Arena.global())
    }

    @JvmStatic
    fun onEvent(json: MemorySegment) {
        eventListener(events.decodeFromString<CoreEvent>(json.reinterpret(Long.MAX_VALUE).getString(0)))
    }

    @JvmStatic
    fun onPosition(ms: Long) {
        positionListener(ms)
    }

    /** Starts the player; the listeners run on its thread. */
    fun start(root: String, onEvent: (CoreEvent) -> Unit, onPosition: (Long) -> Unit) {
        eventListener = onEvent
        positionListener = onPosition
        Arena.ofConfined().use { arena ->
            start.invoke(
                arena.allocateFrom(root),
                callback("onEvent", MemorySegment::class.java, ADDRESS),
                callback("onPosition", Long::class.javaPrimitiveType!!, JAVA_LONG),
            )
        }
    }

    fun send(command: CoreCommand) {
        Arena.ofConfined().use { send.invoke(it.allocateFrom(commands.encodeToString(command))) }
    }

    fun stop() {
        stop.invoke()
    }

    /** Ends the process without Java's exit, which can hang on X11 (see the Rust side). */
    fun exit() {
        exit.invoke()
    }

    fun tags(path: String): CoreTags =
        Arena.ofConfined().use { arena ->
            val text = tags.invoke(arena.allocateFrom(path)) as MemorySegment
            val json = text.reinterpret(Long.MAX_VALUE).getString(0)
            freeText.invoke(text)
            Json.decodeFromString(json)
        }

    fun cover(path: String): ByteArray? =
        Arena.ofConfined().use { arena ->
            val length = arena.allocate(JAVA_LONG)
            val bytes = cover.invoke(arena.allocateFrom(path), length) as MemorySegment
            if (bytes == MemorySegment.NULL) return null
            val size = length.get(JAVA_LONG, 0)
            bytes.reinterpret(size).toArray(java.lang.foreign.ValueLayout.JAVA_BYTE).also { freeCover.invoke(bytes, size) }
        }
}
