package io.github.brainage04.spotless.ui

import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.brainage04.spotless.ui.screens.AlbumScreen
import io.github.brainage04.spotless.ui.screens.ArtistScreen
import io.github.brainage04.spotless.ui.screens.DownloadsScreen
import io.github.brainage04.spotless.ui.screens.HomeScreen
import io.github.brainage04.spotless.ui.screens.LibraryScreen
import io.github.brainage04.spotless.ui.screens.MiniPlayer
import io.github.brainage04.spotless.ui.screens.NowPlayingScreen
import io.github.brainage04.spotless.ui.screens.OnboardingScreen
import io.github.brainage04.spotless.ui.screens.PlaylistScreen
import io.github.brainage04.spotless.ui.screens.QueueScreen
import io.github.brainage04.spotless.ui.screens.SearchScreen
import io.github.brainage04.spotless.ui.screens.SettingsScreen
import io.github.brainage04.spotless.ui.screens.SyncthingSetupScreen
import io.github.brainage04.spotless.ui.theme.AppTheme
import io.github.brainage04.spotless.ui.theme.Background
import io.github.brainage04.spotless.ui.theme.TextSecondary

@Composable
fun App(viewModel: AppViewModel, finish: () -> Unit) {
    val library by viewModel.repository.state.collectAsStateWithLifecycle()
    val playerUi by viewModel.player.ui.collectAsStateWithLifecycle()
    val snackbar = remember { SnackbarHostState() }
    LaunchedEffect(Unit) {
        viewModel.repository.messages.collect { snackbar.showSnackbar(it) }
    }
    CompositionLocalProvider(
        LocalAppViewModel provides viewModel,
        LocalLibrary provides library,
        LocalPlayerUi provides playerUi,
    ) {
        if (!library.hasAccess) {
            OnboardingScreen()
            return@CompositionLocalProvider
        }
        if (viewModel.syncthingSetupOpen) {
            BackHandler { viewModel.closeSyncthingSetup() }
            SyncthingSetupScreen(onDone = { viewModel.closeSyncthingSetup() })
            return@CompositionLocalProvider
        }
        BackHandler { if (!viewModel.back()) finish() }
        Box(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)) {
            Column(Modifier.fillMaxSize()) {
                Box(Modifier.weight(1f)) {
                    val padding = PaddingValues(bottom = if (playerUi.current != null) 72.dp else 8.dp)
                    when (val screen = viewModel.screen) {
                        Screen.Root ->
                            when (viewModel.tab) {
                                Tab.Home -> HomeScreen(padding)
                                Tab.Search -> SearchScreen(padding)
                                Tab.Library -> LibraryScreen(padding)
                                Tab.Downloads -> DownloadsScreen(padding)
                            }
                        is Screen.AlbumDetail -> AlbumScreen(screen.key, padding)
                        is Screen.ArtistDetail -> ArtistScreen(screen.name, padding)
                        is Screen.PlaylistDetail -> PlaylistScreen(screen.name, padding)
                        Screen.Settings -> SettingsScreen(padding)
                    }
                    val miniPlayer = Modifier.align(Alignment.BottomCenter).padding(bottom = 4.dp)
                    AppTheme(darkTheme = true) { MiniPlayer(miniPlayer) }
                }
                BottomBar(viewModel)
            }
            SnackbarHost(snackbar, Modifier.align(Alignment.BottomCenter).padding(bottom = 140.dp))
            if (viewModel.playerExpanded && !viewModel.queueOpen) LightSystemBarIcons()
            AnimatedVisibility(viewModel.playerExpanded, enter = slideInVertically { it }, exit = slideOutVertically { it }) {
                AppTheme(darkTheme = true) { NowPlayingScreen() }
            }
            AnimatedVisibility(viewModel.queueOpen, enter = slideInVertically { it }, exit = slideOutVertically { it }) {
                QueueScreen()
            }
        }
        viewModel.dialog?.let { Dialogs(it, viewModel) }
    }
}

/** The full-screen player is dark in both modes, so the system bars over it need light icons. */
@Composable
private fun LightSystemBarIcons() {
    val window = LocalActivity.current?.window ?: return
    DisposableEffect(window) {
        val bars = WindowCompat.getInsetsController(window, window.decorView)
        val (status, navigation) = bars.isAppearanceLightStatusBars to bars.isAppearanceLightNavigationBars
        bars.isAppearanceLightStatusBars = false
        bars.isAppearanceLightNavigationBars = false
        onDispose {
            bars.isAppearanceLightStatusBars = status
            bars.isAppearanceLightNavigationBars = navigation
        }
    }
}

private const val NAV_BAR_ALPHA = 0.94f

@Composable
private fun BottomBar(viewModel: AppViewModel) {
    NavigationBar(containerColor = Background.copy(alpha = NAV_BAR_ALPHA), tonalElevation = 0.dp) {
        Tab.entries.forEach { tab ->
            NavigationBarItem(
                selected = viewModel.tab == tab,
                onClick = { viewModel.select(tab) },
                icon = {
                    Icon(
                        when (tab) {
                            Tab.Home -> AppIcons.Home
                            Tab.Search -> AppIcons.Search
                            Tab.Library -> AppIcons.Library
                            Tab.Downloads -> AppIcons.Download
                        },
                        null,
                    )
                },
                label = { Text(tab.label) },
                colors =
                    NavigationBarItemDefaults.colors(
                        selectedIconColor = MaterialTheme.colorScheme.onBackground,
                        selectedTextColor = MaterialTheme.colorScheme.onBackground,
                        unselectedIconColor = TextSecondary,
                        unselectedTextColor = TextSecondary,
                        indicatorColor = Color.Transparent,
                    ),
            )
        }
    }
}
