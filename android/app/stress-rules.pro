# THROWAWAY (stall measurement): HostileLibraryTest runs in the app's process and calls app and library code directly.
# Keep what it may call; R8 still optimises (allowoptimization) and shrinks everything else (Compose, Media3, ...).
-keep,allowoptimization class io.github.brainage04.tunemesh.** { *; }
-keep,allowoptimization class kotlin.** { *; }
-keep,allowoptimization class kotlinx.coroutines.** { *; }
-keep class androidx.tracing.** { *; }
