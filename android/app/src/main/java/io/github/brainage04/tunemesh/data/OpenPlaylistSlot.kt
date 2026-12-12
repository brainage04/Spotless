package io.github.brainage04.tunemesh.data

class OpenPlaylistSlot {
    data class Ticket(val name: String?, val generation: Long)

    private var name: String? = null
    private var generation = 0L

    val current: Ticket
        @Synchronized get() = Ticket(name, generation)

    @Synchronized
    fun open(name: String): Boolean {
        if (this.name == name) return false
        this.name = name
        generation++
        return true
    }

    @Synchronized
    fun close(name: String, onClosed: () -> Unit): Boolean {
        if (this.name != name) return false
        this.name = null
        generation++
        onClosed()
        return true
    }

    @Synchronized
    fun ifCurrent(ticket: Ticket, apply: () -> Unit): Boolean {
        if (ticket.generation != generation) return false
        apply()
        return true
    }
}
