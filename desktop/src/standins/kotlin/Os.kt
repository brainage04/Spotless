package android.os

import java.io.File
import java.nio.file.FileSystems
import java.nio.file.Path
import java.nio.file.StandardWatchEventKinds.ENTRY_CREATE
import java.nio.file.StandardWatchEventKinds.ENTRY_DELETE
import java.nio.file.StandardWatchEventKinds.ENTRY_MODIFY
import java.nio.file.StandardWatchEventKinds.OVERFLOW
import java.nio.file.WatchKey
import java.util.concurrent.ConcurrentHashMap
import kotlin.concurrent.thread

object Environment {
    fun isExternalStorageManager() = true
}

/** Reports every change of a folder's entries, whatever [mask] asks for. */
@Suppress("UNUSED_PARAMETER") // WatchService watches all entry changes, not Android's event mask.
abstract class FileObserver(private val directory: File, mask: Int) {
    private var key: WatchKey? = null

    abstract fun onEvent(event: Int, path: String?)

    fun startWatching() {
        key = directory.toPath().register(watcher, ENTRY_CREATE, ENTRY_DELETE, ENTRY_MODIFY).also { observers[it] = this }
    }

    fun stopWatching() {
        key?.let {
            it.cancel()
            observers -= it
        }
    }

    companion object {
        const val CLOSE_WRITE = 0x8
        const val MOVED_FROM = 0x40
        const val MOVED_TO = 0x80
        const val CREATE = 0x100
        const val DELETE = 0x200

        private val watcher = FileSystems.getDefault().newWatchService()
        private val observers = ConcurrentHashMap<WatchKey, FileObserver>()

        init {
            thread(isDaemon = true, name = "file-observer") {
                while (true) {
                    val key = watcher.take()
                    for (event in key.pollEvents()) {
                        val changed = if (event.kind() == OVERFLOW) "." else (event.context() as Path).toString()
                        observers[key]?.onEvent(0, changed)
                    }
                    if (!key.reset()) observers.remove(key)?.onEvent(0, ".")
                }
            }
        }
    }
}
