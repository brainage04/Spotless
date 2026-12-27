package io.github.brainage04.spotless.desktop

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Button
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.VerticalDivider
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import io.github.brainage04.spotless.ui.AppViewModel
import io.github.brainage04.spotless.ui.BackBar
import io.github.brainage04.spotless.ui.Dialogs
import io.github.brainage04.spotless.ui.Tab
import io.github.brainage04.spotless.playback.CoreCommand
import io.github.brainage04.spotless.playback.SpotlessCore
import java.io.File
import io.github.brainage04.spotless.ui.LocalAppViewModel
import io.github.brainage04.spotless.ui.LocalLibrary
import io.github.brainage04.spotless.ui.LocalPlayerUi
import io.github.brainage04.spotless.ui.Screen
import io.github.brainage04.spotless.ui.screens.AlbumScreen
import io.github.brainage04.spotless.ui.screens.ArtistScreen
import io.github.brainage04.spotless.ui.screens.HomeScreen
import io.github.brainage04.spotless.ui.screens.LibraryScreen
import io.github.brainage04.spotless.ui.screens.MiniPlayer
import io.github.brainage04.spotless.ui.screens.NowPlayingScreen
import io.github.brainage04.spotless.ui.screens.PlaylistScreen
import io.github.brainage04.spotless.ui.screens.QueueScreen
import io.github.brainage04.spotless.ui.screens.SearchScreen
import io.github.brainage04.spotless.ui.theme.AppTheme

private val PagePadding = PaddingValues(bottom = 8.dp)
private val SidePaneWidth = 360.dp

/** The phone's library, page and player side by side. */
@Composable
fun DesktopApp(viewModel: AppViewModel) {
    val library by viewModel.repository.state.collectAsState()
    val playerUi by viewModel.player.ui.collectAsState()
    val snackbar = remember { SnackbarHostState() }
    LaunchedEffect(Unit) { viewModel.repository.messages.collect { snackbar.showSnackbar(it) } }
    CompositionLocalProvider(LocalAppViewModel provides viewModel, LocalLibrary provides library, LocalPlayerUi provides playerUi) {
        Box(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)) {
            Row(Modifier.fillMaxSize()) {
                Column(Modifier.width(SidePaneWidth)) {
                    Row(Modifier.padding(horizontal = 8.dp)) {
                        TextButton(onClick = { viewModel.select(Tab.Home) }) { Text("Home") }
                        TextButton(onClick = { viewModel.select(Tab.Search) }) { Text("Search") }
                    }
                    Box(Modifier.weight(1f)) { LibraryScreen(PagePadding) }
                    if (!viewModel.playerExpanded) MiniPlayer(Modifier.padding(bottom = 8.dp))
                }
                VerticalDivider()
                Box(Modifier.weight(1f)) { Page(viewModel) }
                if (viewModel.playerExpanded && playerUi.current != null) {
                    Box(Modifier.width(SidePaneWidth)) { if (viewModel.queueOpen) QueueScreen() else NowPlayingScreen() }
                }
            }
            SnackbarHost(snackbar, Modifier.align(Alignment.BottomCenter).padding(bottom = 16.dp))
        }
        viewModel.dialog?.let { Dialogs(it, viewModel) }
    }
}

@Composable
private fun Page(viewModel: AppViewModel) {
    when (val screen = viewModel.screen) {
        Screen.Root -> if (viewModel.tab == Tab.Search) SearchScreen(PagePadding) else HomeScreen(PagePadding)
        is Screen.AlbumDetail -> AlbumScreen(screen.key, PagePadding)
        is Screen.ArtistDetail -> ArtistScreen(screen.name, PagePadding)
        is Screen.PlaylistDetail -> PlaylistScreen(screen.name, PagePadding)
        Screen.Settings -> Settings(viewModel)
    }
}

@Composable
private fun Settings(viewModel: AppViewModel) {
    val library = LocalLibrary.current
    var path by remember(library.root) { mutableStateOf(library.root.path) }
    var error by remember { mutableStateOf(false) }
    Column(Modifier.padding(16.dp)) {
        BackBar("Settings", onBack = { viewModel.back() })
        OutlinedTextField(path, { path = it; error = false }, label = { Text("Library folder") }, singleLine = true, isError = error)
        if (error) Text("Choose an existing folder", color = MaterialTheme.colorScheme.error)
        Button(onClick = {
            val folder = File(path.trim())
            error = !folder.isAbsolute || !folder.isDirectory
            if (!error && folder != library.root) {
                SpotlessCore.send(CoreCommand.Library(folder.path))
                viewModel.repository.setLibraryRoot(folder.path)
            }
        }) { Text("Apply") }
        val index = library.index
        Text("${index.tracks.size} songs, ${index.albums.size} albums, ${index.artists.size} artists, ${library.playlists.size} playlists")
        Button(onClick = viewModel.repository::refreshAsync, enabled = !library.scanning) {
            Text(if (library.scanning) "Scanning…" else "Rescan now")
        }
        library.error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        Text("Volume")
        androidx.compose.material3.Slider(
            value = LocalPlayerUi.current.volume,
            onValueChange = { SpotlessCore.send(CoreCommand.Volume(it)) },
            valueRange = 0f..100f,
        )
    }
}

/** Dark like the GTK app: Compose cannot read the desktop's dark setting on Linux. */
@Composable
fun DesktopTheme(content: @Composable () -> Unit) = AppTheme(darkTheme = true, content = content)
