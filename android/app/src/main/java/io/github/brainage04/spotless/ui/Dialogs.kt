package io.github.brainage04.spotless.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.brainage04.spotless.library.LibraryFormat
import io.github.brainage04.spotless.library.Track
import io.github.brainage04.spotless.ui.screens.PlaylistArt
import io.github.brainage04.spotless.ui.theme.TextSecondary

@Composable
internal fun Dialogs(request: DialogRequest, viewModel: AppViewModel) {
    val dismiss = { viewModel.dialog = null }
    when (request) {
        is DialogRequest.AddToPlaylist -> AddToPlaylistDialog(request.tracks, viewModel, dismiss)
        is DialogRequest.CreatePlaylist ->
            NameDialog(
                title = "Give your playlist a name",
                initial = "",
                confirm = "Create",
                onDismiss = dismiss,
            ) { name ->
                viewModel.repository.createPlaylist(name, request.tracks)
                dismiss()
            }
        is DialogRequest.RenamePlaylist ->
            NameDialog(
                title = "Rename playlist",
                initial = request.name,
                confirm = "Rename",
                onDismiss = dismiss,
            ) { name ->
                viewModel.renamePlaylist(request.name, name)
                dismiss()
            }
        is DialogRequest.DeletePlaylist ->
            ConfirmDialog(
                title = "Delete \"${request.name}\"?",
                body = "The playlist file is removed on every device. The songs stay in your library.",
                confirm = "Delete",
                onDismiss = dismiss,
            ) {
                viewModel.deletePlaylist(request.name)
                dismiss()
            }
        is DialogRequest.DeleteTrack ->
            ConfirmDialog(
                title = "Delete \"${request.track.title}\"?",
                body =
                    "This deletes ${request.track.path} from the library on every device that syncs it. " +
                        "Playlists keep it as an unavailable entry. This cannot be undone.",
                confirm = "Delete everywhere",
                onDismiss = dismiss,
            ) {
                viewModel.deleteTrack(request.track)
                dismiss()
            }
    }
}

@Composable
private fun AddToPlaylistDialog(tracks: List<Track>, viewModel: AppViewModel, onDismiss: () -> Unit) {
    val library = viewModel.repository.state.collectAsStateWithLifecycle().value
    val playlists = library.playlists.filter { !it.isLikedSongs }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(if (tracks.size == 1) "Add to playlist" else "Add ${tracks.size} songs to playlist") },
        text = {
            LazyColumn(Modifier.heightIn(max = 360.dp)) {
                item {
                    Row(
                        Modifier.fillMaxWidth()
                            .clickable { viewModel.dialog = DialogRequest.CreatePlaylist(tracks) }
                            .padding(vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Box(
                            Modifier.size(48.dp).background(MaterialTheme.colorScheme.surfaceContainerHighest),
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(AppIcons.Add, null)
                        }
                        Spacer(Modifier.width(12.dp))
                        Text("New playlist", fontWeight = FontWeight.SemiBold)
                    }
                }
                items(playlists, key = { it.name }) { playlist ->
                    Row(
                        Modifier.fillMaxWidth()
                            .clickable {
                                viewModel.repository.addToPlaylist(playlist.name, tracks)
                                onDismiss()
                            }
                            .padding(vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        PlaylistArt(playlist, Modifier.size(48.dp), 48.dp)
                        Spacer(Modifier.width(12.dp))
                        Column {
                            Text(playlist.name, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            Text(songCount(playlist.size), color = TextSecondary, style = MaterialTheme.typography.bodySmall)
                        }
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
        textContentColor = MaterialTheme.colorScheme.onSurface,
    )
}

@Composable
private fun NameDialog(title: String, initial: String, confirm: String, onDismiss: () -> Unit, onConfirm: (String) -> Unit) {
    val field = rememberTextFieldState(initial)
    val name = field.text.trim().toString()
    val reserved = name.equals(LibraryFormat.LIKED_SONGS, ignoreCase = true)
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = {
            Column {
                OutlinedTextField(state = field, lineLimits = TextFieldLineLimits.SingleLine, label = { Text("Name") })
                if (reserved) Text("\"${LibraryFormat.LIKED_SONGS}\" is reserved", color = MaterialTheme.colorScheme.error)
            }
        },
        confirmButton = { TextButton(onClick = { onConfirm(name) }, enabled = name.isNotEmpty() && !reserved) { Text(confirm) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

@Composable
private fun ConfirmDialog(title: String, body: String, confirm: String, onDismiss: () -> Unit, onConfirm: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = { Text(body) },
        confirmButton = { TextButton(onClick = onConfirm) { Text(confirm, color = MaterialTheme.colorScheme.error) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}
