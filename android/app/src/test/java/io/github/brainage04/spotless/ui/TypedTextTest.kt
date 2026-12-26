package io.github.brainage04.spotless.ui

import android.content.ComponentName
import android.os.Bundle
import android.os.Environment
import android.os.Parcel
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import androidx.lifecycle.ViewModelProvider
import io.github.brainage04.spotless.MainActivity
import io.github.brainage04.spotless.SpotlessApp
import io.github.brainage04.spotless.library.RawTags
import io.github.brainage04.spotless.library.Track
import io.github.brainage04.spotless.playback.PlaybackService
import org.junit.After
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.junit.runners.model.FrameworkMethod
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.internal.bytecode.InstrumentationConfiguration
import org.robolectric.shadows.ShadowEnvironment

private const val LINKS = "Links or searches, one per line"
private const val SAVE_TIMEOUT_MS = 10_000L
private const val LONG_TITLE = 500

/** The user granted All files access. Robolectric has no shared storage to grant it on. */
@Implements(Environment::class)
class AllFilesAccess : ShadowEnvironment() {
    companion object {
        @Suppress("FunctionOnlyReturningConstant") // the signature is Android's
        @Implementation
        @JvmStatic
        fun isExternalStorageManager(): Boolean = true
    }
}

/** The fuzz tests run in the same process and add calls to Jazzer to the app's classes, which Robolectric's own copy has to find. */
class RunnerBesideJazzer(testClass: Class<*>) : RobolectricTestRunner(testClass) {
    override fun createClassLoaderConfig(method: FrameworkMethod): InstrumentationConfiguration =
        InstrumentationConfiguration.Builder(super.createClassLoaderConfig(method))
            .doNotAcquirePackage("com.code_intelligence.jazzer.")
            .build()
}

/** Android closes an app in the background and starts it again, here on a phone turned sideways, with nothing but the state it saved. */
@RunWith(RunnerBesideJazzer::class)
@Config(sdk = [35], qualifiers = "w411dp-h891dp", shadows = [AllFilesAccess::class])
class TypedTextTest {
    @get:Rule val compose = createEmptyComposeRule()
    @get:Rule val library = TemporaryFolder()

    private lateinit var activity: ActivityController<MainActivity>

    @Before
    fun open() {
        val app = RuntimeEnvironment.getApplication() as SpotlessApp
        shadowOf(app).declareComponentUnbindable(ComponentName(app, PlaybackService::class.java))
        app.settings.syncthingSetupSeen = true
        app.repository.setLibraryRoot(library.root.absolutePath)
        activity = Robolectric.buildActivity(MainActivity::class.java).setup()
    }

    @After
    fun close() {
        activity.close()
    }

    private fun closeAndRestore() {
        val state = Bundle()
        activity.pause().stop().saveInstanceState(state).destroy()
        val parcel = Parcel.obtain()
        state.writeToParcel(parcel, 0)
        parcel.setDataPosition(0)
        val saved = parcel.readBundle(MainActivity::class.java.classLoader)
        parcel.recycle()
        RuntimeEnvironment.setQualifiers("w891dp-h411dp-land")
        activity = Robolectric.buildActivity(MainActivity::class.java).setup(saved)
    }

    @Test
    fun aRequestAndItsTabComeBack() {
        compose.onNodeWithText("Downloads").performClick()
        compose.onNode(hasSetTextAction() and hasText(LINKS)).performTextInput("artist - song")
        closeAndRestore()
        compose.onNode(hasSetTextAction() and hasText(LINKS)).assertTextContains("artist - song")
    }

    @Test
    fun aNewPlaylistsNameAndSongsComeBack() {
        val song = Track.fromTags("Artist/Album/Song.mp3", RawTags(), size = 1, modifiedMs = 1)
        ViewModelProvider(activity.get())[AppViewModel::class.java].dialog = DialogRequest.CreatePlaylist(listOf(song))
        compose.onNode(hasSetTextAction() and hasText("Name")).performTextInput("Road trip")
        closeAndRestore()
        compose.onNode(hasSetTextAction() and hasText("Name")).assertTextContains("Road trip")
        compose.onNodeWithText("Create").performClick()
        compose.waitUntil(SAVE_TIMEOUT_MS) { library.root.walk().any { it.name == "Road trip.m3u8" && song.path in it.readText() } }
    }

    @Test
    fun aPlaylistTooLongToSaveIsNotRead() {
        val songs =
            object : AbstractList<Track>() {
                override val size = MAX_SAVED_DIALOG_SONGS + 1

                override fun get(index: Int): Track = error("read song $index")
            }
        ViewModelProvider(activity.get())[AppViewModel::class.java].dialog = DialogRequest.CreatePlaylist(songs)
        closeAndRestore()
        compose.onNode(hasSetTextAction() and hasText("Name")).assertDoesNotExist()
    }

    @Test
    fun songsWithLongNamesAreSavedOnlyWhileTheyFit() {
        val song = Track.fromTags("Artist/Album/Song.mp3", RawTags(title = "a".repeat(LONG_TITLE)), size = 1, modifiedMs = 1)
        assertNotNull(DialogRequest.CreatePlaylist(listOf(song)).toSaved())
        assertNull(DialogRequest.CreatePlaylist(List(MAX_SAVED_DIALOG_SONGS) { song }).toSaved())
    }
}
