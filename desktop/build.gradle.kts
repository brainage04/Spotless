import java.net.URI
import java.util.jar.Attributes
import java.util.jar.JarOutputStream
import java.util.jar.Manifest
import org.jetbrains.compose.desktop.application.dsl.AotMode
import org.jetbrains.compose.desktop.application.dsl.TargetFormat
import org.jetbrains.compose.desktop.application.tasks.AbstractJPackageTask

plugins {
    val kotlin = "2.5.0"
    id("org.jetbrains.kotlin.jvm") version kotlin
    id("org.jetbrains.kotlin.plugin.compose") version kotlin
    id("org.jetbrains.kotlin.plugin.serialization") version kotlin
    id("org.jetbrains.compose") version "1.13.0"
}

/**
 * The Android app's own files, compiled as they are. What they use of Android is in `src/standins`; the app's
 * player connection, settings and application class have a desktop version in `src/main`.
 */
val androidFiles =
    listOf(
        "library/",
        "data/CoverLoader.kt",
        "data/LibraryRepository.kt",
        "data/LibraryScanner.kt",
        "data/OpenPlaylistSlot.kt",
        "data/RefreshGate.kt",
        "ui/AppIcons.kt",
        "ui/AppViewModel.kt",
        "ui/Components.kt",
        "ui/Dialogs.kt",
        "ui/screens/DetailScreens.kt",
        "ui/screens/HomeScreen.kt",
        "ui/screens/PlayerScreens.kt",
        "ui/screens/SearchLibraryScreens.kt",
        "ui/theme/",
    )

val fromAndroid =
    tasks.register<Sync>("fromAndroid") {
        val app = "io/github/brainage04/spotless"
        from("../android/app/src/main/java") { androidFiles.forEach { include("$app/$it") } }
        into(layout.buildDirectory.dir("generated/fromAndroid"))
    }

kotlin {
    jvmToolchain(25)
    sourceSets.main {
        kotlin.srcDir(fromAndroid)
        kotlin.srcDir("src/standins/kotlin")
    }
}

dependencies {
    val compose = "1.13.0"
    implementation(project.dependencies.compose.desktop.currentOs)
    implementation("org.jetbrains.compose.material3:material3:$compose")
    implementation("org.jetbrains.androidx.lifecycle:lifecycle-runtime-compose:2.11.0")
    implementation("org.jetbrains.androidx.lifecycle:lifecycle-viewmodel-savedstate:2.11.0")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-swing:1.11.0")
    implementation("org.jetbrains.kotlinx:kotlinx-serialization-json:1.11.0")
}

/** The folder holding `libspotless_embed.so` (built by Cargo in `../linux`). */
val embedDir = providers.gradleProperty("embedDir").orElse("../linux/target/release")

val nativeLibrary =
    tasks.register<Sync>("nativeLibrary") {
        from(embedDir) { include("libspotless_embed.so") }
        into(layout.buildDirectory.dir("native/linux-x64"))
        doLast { check(destinationDir.resolve("libspotless_embed.so").isFile) { "no libspotless_embed.so in ${embedDir.get()}" } }
    }

compose.desktop {
    application {
        mainClass = "io.github.brainage04.spotless.desktop.MainKt"
        jvmArgs +=
            listOf(
                "--enable-native-access=ALL-UNNAMED",
                "-XX:+UseSerialGC",
                "-Xmx256m",
                "-Xss512k",
                "-XX:ReservedCodeCacheSize=48m",
            )
        nativeDistributions {
            targetFormats(TargetFormat.AppImage)
            packageName = "spotless-compose"
            packageVersion = "0.1.0"
            modules("jdk.unsupported")
            appResourcesRootDir.set(layout.dir(nativeLibrary.map { it.destinationDir.parentFile }))
        }
        buildTypes.release {
            aot { mode = AotMode.AotPrebuild }
            proguard {
                obfuscate = false
                configurationFiles.from("proguard-rules.pro")
            }
        }
    }
}

// JDK 25's Linux launcher can crash with a long classpath: https://bugs.openjdk.org/browse/JDK-8380085
tasks.withType<AbstractJPackageTask>().matching { it.targetFormat == TargetFormat.AppImage && it.name.endsWith("DistributableImpl") }.configureEach {
    val launcherConfig = destinationDir.file(packageName.map { "$it/lib/app/$it.cfg" })
    doLast {
        val config = launcherConfig.get().asFile
        val prefix = "app.classpath=\$APPDIR/"
        val (jars, settings) = config.readLines().partition { it.startsWith(prefix) }
        check(jars.isNotEmpty()) { "$config lists no jars" }
        val manifest = Manifest()
        manifest.mainAttributes[Attributes.Name.MANIFEST_VERSION] = "1.0"
        manifest.mainAttributes[Attributes.Name.CLASS_PATH] =
            jars.joinToString(" ") { URI(null, null, it.removePrefix(prefix), null).rawPath }
        JarOutputStream(config.resolveSibling("classpath.jar").outputStream(), manifest).close()
        val section = settings.indexOf("[Application]") + 1
        check(section > 0) { "$config has no [Application] section" }
        config.writeText((settings.take(section) + "${prefix}classpath.jar" + settings.drop(section)).joinToString("\n", postfix = "\n"))
    }
}
