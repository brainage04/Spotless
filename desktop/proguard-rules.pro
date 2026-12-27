# The Rust library calls these by name (SpotlessCore.kt).
-keepclassmembers class io.github.brainage04.spotless.playback.SpotlessCore { public static void on*(...); }

-keepattributes *Annotation*, InnerClasses, Signature
-keepclassmembers @kotlinx.serialization.Serializable class ** {
    static ** Companion;
    *** Companion;
    kotlinx.serialization.KSerializer serializer(...);
}
-keep class **$$serializer { *; }
-dontwarn kotlinx.serialization.**
-dontwarn kotlinx.coroutines.debug.**
# `invoke` takes whatever the native function takes; ProGuard looks for each variant.
-dontwarn java.lang.invoke.MethodHandle
