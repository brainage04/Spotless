package android.util

object Log {
    fun w(tag: String, message: String, error: Throwable? = null) = System.getLogger(tag).log(System.Logger.Level.WARNING, message, error)
}
