package io.github.brainage04.spotless.desktop

import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Recomposer
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEvent
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isAltPressed
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.type
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Window
import androidx.compose.ui.window.application
import androidx.compose.ui.window.rememberWindowState
import io.github.brainage04.spotless.SpotlessApp
import io.github.brainage04.spotless.library.Track
import io.github.brainage04.spotless.playback.SpotlessCore
import io.github.brainage04.spotless.ui.AppViewModel
import io.github.brainage04.spotless.ui.Screen
import io.github.brainage04.spotless.ui.Tab
import io.github.brainage04.spotless.ui.screens.ResolvedEntries
import java.awt.Dimension
import java.io.File
import javax.swing.SwingUtilities
import kotlin.concurrent.thread
import kotlin.system.exitProcess
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.delay

private const val USAGE = "usage: spotless-compose --library <folder>"
private const val NAME = "spotless-compose"

/** The GTK app's window. */
private val WindowSize = DpSize(1280.dp, 820.dp)
private val SmallestWindow = Dimension(1080, 640)

private fun xdg(variable: String, fallback: String) =
    File(System.getenv(variable) ?: "${System.getProperty("user.home")}/$fallback", NAME)

private fun libraryFolder(args: Array<String>): File {
    if (args.size == 2 && args[0] == "--library") return File(args[1]).absoluteFile
    // The build's training run starts the app without arguments.
    if (training) return File(checkNotNull(System.getenv("SPOTLESS_TRAINING_LIBRARY")) { "SPOTLESS_TRAINING_LIBRARY is not set" })
    System.err.println(USAGE)
    exitProcess(2)
}

private val training = System.getProperty("compose.aot.training-run") == "true"

fun main(args: Array<String>) {
    val app = SpotlessApp(libraryFolder(args), xdg("XDG_STATE_HOME", ".local/state"), xdg("XDG_CACHE_HOME", ".cache"))
    app.start()
    val viewModel = app.viewModel
    viewModel.playerBesidePage = true
    viewModel.playerExpanded = true
    System.getenv("SPOTLESS_CONTROL_FIFO")?.let { control(File(it), viewModel) }
    application(exitProcessOnExit = false) {
        Window(
            onCloseRequest = ::exitApplication,
            state = rememberWindowState(size = WindowSize),
            title = "Spotless",
            onKeyEvent = { shortcut(it, viewModel) },
        ) {
            LaunchedEffect(Unit) {
                window.minimumSize = SmallestWindow
                app.raiseWindow = {
                    SwingUtilities.invokeLater {
                        window.isMinimized = false
                        window.toFront()
                    }
                }
                app.closeWindow = { SwingUtilities.invokeLater(::exitApplication) }
            }
            if (training) {
                LaunchedEffect(Unit) {
                    train(app)
                    exitApplication()
                }
            }
            DesktopTheme { DesktopApp(viewModel) }
        }
    }
    viewModel.player.disconnect()
    // The training run's cache is written by Java's own exit.
    if (training) exitProcess(0) else SpotlessCore.exit()
}

private fun shortcut(event: KeyEvent, viewModel: AppViewModel): Boolean {
    if (event.type != KeyEventType.KeyDown) return false
    when {
        event.isCtrlPressed && event.key == Key.F -> viewModel.select(Tab.Search)
        event.isCtrlPressed && event.isAltPressed && event.key == Key.Q -> viewModel.queueOpen = !viewModel.queueOpen
        event.isCtrlPressed && event.key == Key.Q -> viewModel.app.closeWindow()
        event.key == Key.Spacebar && viewModel.tab != Tab.Search && viewModel.screen != Screen.Settings && viewModel.dialog == null ->
            viewModel.player.togglePlay()
        event.isCtrlPressed && event.key == Key.DirectionRight -> viewModel.player.next()
        event.isCtrlPressed && event.key == Key.DirectionLeft -> viewModel.player.previous()
        event.isAltPressed && event.key == Key.DirectionLeft -> viewModel.back()
        else -> return false
    }
    return true
}

/** Opens every page once, so the start-up cache holds their classes. */
private suspend fun train(app: SpotlessApp) {
    val state = app.repository.state
    while (!state.value.loaded || state.value.scanning) delay(0.1.seconds)
    val index = state.value.index
    val pages =
        listOf(Screen.PlaylistDetail(state.value.playlists.last().name), Screen.AlbumDetail(index.albums.first().key)) +
            Screen.ArtistDetail(index.artists.first().name)
    for (page in pages) {
        app.viewModel.push(page)
        delay(2.seconds)
    }
    app.viewModel.play("training", index.tracks.take(2), 0)
    delay(2.seconds)
    app.viewModel.queueOpen = true
    delay(1.seconds)
    app.viewModel.player.togglePlay()
}

/** For the measurements: reads the GTK app's action names and routes from a named pipe. */
private fun control(fifo: File, viewModel: AppViewModel) {
    thread(isDaemon = true, name = "control") {
        fifo.forEachLine { line ->
            val argument = line.substringAfter(' ', "")
            SwingUtilities.invokeLater {
                when (line.substringBefore(' ')) {
                    "navigate" -> navigate(viewModel, argument)
                    "play-route" -> viewModel.play(argument.substringAfter(':'), tracks(viewModel, argument), 0, shuffle = false)
                    "toggle-queue" -> viewModel.queueOpen = !viewModel.queueOpen
                    "play-pause" -> viewModel.player.togglePlay()
                    "profile" -> println("recompositions $argument ${Recomposer.runningRecomposers.value.sumOf { it.changeCount }}")
                    "quit" -> viewModel.app.closeWindow()
                    else -> error("unknown command: $line")
                }
            }
        }
    }
}

private fun navigate(viewModel: AppViewModel, route: String) {
    val name = route.substringAfter(':', "")
    when (route.substringBefore(':')) {
        "home" -> viewModel.select(Tab.Home)
        "settings" -> viewModel.push(Screen.Settings)
        "album" -> viewModel.push(Screen.AlbumDetail(viewModel.repository.state.value.index.albums.first { it.title == name }.key))
        "artist" -> viewModel.openArtist(name)
        "playlist" -> viewModel.push(Screen.PlaylistDetail(name))
        else -> error("unknown route: $route")
    }
}

private fun tracks(viewModel: AppViewModel, route: String): List<Track> {
    val state = viewModel.repository.state.value
    val playlist = checkNotNull(state.openPlaylist) { "Playlist hasn't loaded: $route" }
    check(playlist.name == route.substringAfter(':')) { "Wrong playlist: ${playlist.name}" }
    return ResolvedEntries.of(playlist, state.index).playable
}
