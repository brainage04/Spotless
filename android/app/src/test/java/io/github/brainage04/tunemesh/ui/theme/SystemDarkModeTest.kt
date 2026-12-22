package io.github.brainage04.tunemesh.ui.theme

import android.app.Application
import android.graphics.Color as AndroidColor
import android.util.TypedValue
import android.view.ContextThemeWrapper
import androidx.activity.ComponentActivity
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import io.github.brainage04.tunemesh.R
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

private const val DARK_LUMINANCE = 0.2f
private const val LIGHT_LUMINANCE = 0.8f

/** The app follows the device's dark mode: night gets the dark scheme and window, day the light ones. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
class SystemDarkModeTest {
    @get:Rule val compose = createAndroidComposeRule<ComponentActivity>()

    private fun backgrounds(): Pair<Float, Float> {
        var scheme = Float.NaN
        compose.setContent { AppTheme { scheme = MaterialTheme.colorScheme.background.luminance() } }
        compose.waitForIdle()
        val value = TypedValue()
        val themed = ContextThemeWrapper(compose.activity, R.style.Theme_TuneMesh)
        assertTrue(themed.theme.resolveAttribute(android.R.attr.windowBackground, value, true))
        return scheme to AndroidColor.luminance(value.data)
    }

    @Test
    @Config(qualifiers = "night")
    fun nightDeviceGetsDarkSchemeAndWindow() {
        val (scheme, window) = backgrounds()
        assertTrue(scheme < DARK_LUMINANCE)
        assertTrue(window < DARK_LUMINANCE)
    }

    @Test
    @Config(qualifiers = "notnight")
    fun dayDeviceGetsLightSchemeAndWindow() {
        val (scheme, window) = backgrounds()
        assertTrue(scheme > LIGHT_LUMINANCE)
        assertTrue(window > LIGHT_LUMINANCE)
    }
}
