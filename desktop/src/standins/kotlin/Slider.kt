@file:JvmName("SliderStandIn")
@file:Suppress("PackageDirectoryMismatch")

package androidx.compose.material3

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier

/** What [Slider]'s own drawing gets, under the names of the Android app's Material version. */
class SliderPosition(val value: Float, val valueRange: ClosedFloatingPointRange<Float>)

/** The overload of the Android app's Material version; 1.13 keeps only the one that takes a [SliderState]. */
@Composable
fun Slider(
    value: Float,
    onValueChange: (Float) -> Unit,
    onValueChangeFinished: () -> Unit,
    thumb: @Composable (SliderPosition) -> Unit,
    track: @Composable (SliderPosition) -> Unit,
    modifier: Modifier = Modifier,
) {
    val state = remember { SliderState(value) }
    state.value = value
    Slider(
        state = state,
        onValueChange = onValueChange,
        modifier = modifier,
        onValueChangeFinished = onValueChangeFinished,
        thumb = { thumb(SliderPosition(it.value, it.trackRange)) },
        track = { track(SliderPosition(it.value, it.trackRange)) },
    )
}
