package io.github.brainage04.tunemesh.data

import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.sync.Mutex

class RefreshGate(private val mutex: Mutex) {
    private val queued = AtomicBoolean(false)

    val isQueued: Boolean
        get() = queued.get()

    suspend fun run(block: () -> Unit) {
        if (!queued.compareAndSet(false, true)) return
        var locked = false
        try {
            mutex.lock()
            locked = true
        } finally {
            if (!locked) queued.set(false)
        }
        try {
            queued.set(false)
            block()
        } finally {
            mutex.unlock()
        }
    }
}
