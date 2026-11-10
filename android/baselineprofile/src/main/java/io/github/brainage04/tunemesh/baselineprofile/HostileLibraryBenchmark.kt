@file:OptIn(androidx.benchmark.ExperimentalBenchmarkConfigApi::class, androidx.benchmark.perfetto.ExperimentalPerfettoCaptureApi::class)

package io.github.brainage04.tunemesh.baselineprofile

import androidx.benchmark.macro.BaselineProfileMode
import androidx.benchmark.macro.CompilationMode
import androidx.benchmark.macro.FrameTimingMetric
import androidx.benchmark.macro.MacrobenchmarkScope
import androidx.benchmark.macro.Metric
import androidx.benchmark.macro.StartupMode
import androidx.benchmark.macro.StartupTimingMetric
import androidx.benchmark.macro.junit4.MacrobenchmarkRule
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.filters.LargeTest
import androidx.test.uiautomator.By
import org.junit.BeforeClass
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/**
 * The hostile-library flows on the minified benchmark build (`benchmarkRelease`): start, search, the 40,000-track album, a 250,000-entry
 * playlist, the Downloads tab and scrolling Your Library. Each reports [MainThreadStallMetric] (budget: no main-thread stall or frame over
 * 100 ms) and the frame timings; every iteration leaves a Perfetto trace in the test output. Run on the emulator only:
 * ```sh
 * ANDROID_SERIAL=emulator-5554 ./gradlew --no-daemon :baselineprofile:connectedBenchmarkReleaseAndroidTest
 * ```
 */
@LargeTest
@RunWith(AndroidJUnit4::class)
class HostileLibraryBenchmark {
    @get:Rule val rule = MacrobenchmarkRule()

    @Test
    fun startup() =
        measure(
            listOf(StartupTimingMetric(), FrameTimingMetric(), MainThreadStallMetric(afterFirstFrame = true)),
            StartupMode.COLD,
            // Scans the library on the first run; the process is killed after setup, so each start reads the tag cache.
            setup = {
                openApp()
                pressHome()
            },
        ) {
            startActivityAndWait()
            device.waitFor(By.text("Recently added"))
            device.waitFor(By.text("Your playlists"))
        }

    @Test
    fun search() =
        measure(
            setup = {
                openApp()
                tab("Search")
            }
        ) {
            searchFor(ALBUM_QUERY)
        }

    @Test
    fun openHugeAlbum() =
        measure(
            setup = {
                openApp()
                searchFor(ALBUM_QUERY)
                waitUntilIdle()
            }
        ) {
            openSearchResult(ALBUM_QUERY)
            device.waitFor(By.textStartsWith("Album • "))
            fling(3)
        }

    @Test
    fun openHugePlaylist() =
        measure(
            setup = {
                openApp()
                searchFor(PLAYLIST_QUERY)
                waitUntilIdle()
            }
        ) {
            openSearchResult(PLAYLIST_QUERY)
            device.waitFor(By.text("Edit order"))
            fling(3)
        }

    @Test
    fun downloadsTab() =
        measure(
            setup = {
                openApp()
                tab("Home")
            }
        ) {
            click(By.text("Downloads"))
            device.waitFor(By.text("Requests"))
            fling(3)
        }

    @Test
    fun scrollLibrary() =
        measure(
            setup = {
                openApp()
                tab("Your Library")
                waitUntilIdle()
            }
        ) {
            fling(5)
        }

    private fun measure(
        metrics: List<Metric> = listOf(FrameTimingMetric(), MainThreadStallMetric()),
        startupMode: StartupMode? = null,
        setup: MacrobenchmarkScope.() -> Unit,
        block: MacrobenchmarkScope.() -> Unit,
    ) =
        rule.measureRepeated(
            packageName = PACKAGE,
            metrics = metrics,
            compilationMode = CompilationMode.Partial(BaselineProfileMode.UseIfAvailable),
            startupMode = startupMode,
            iterations = ITERATIONS,
            experimentalConfig =
                if (androidx.test.platform.app.InstrumentationRegistry.getArguments().getString("profileTrace") == "true")
                    androidx.benchmark.ExperimentalConfig(perfettoConfig = androidx.benchmark.perfetto.PerfettoConfig.Text(PROFILE_CONFIG))
                else androidx.benchmark.ExperimentalConfig(),
            setupBlock = setup,
            measureBlock = block,
        )

    companion object {
        private const val ITERATIONS = 3

        /** THROWAWAY: the default categories plus dalvik, binder, block I/O, page cache and 1 kHz CPU call-stack sampling of the app. */
        private val PROFILE_CONFIG =
            """
            buffers { size_kb: 196608 fill_policy: RING_BUFFER }
            buffers { size_kb: 16384 fill_policy: RING_BUFFER }
            data_sources { config { name: "linux.ftrace" target_buffer: 0 ftrace_config {
              ftrace_events: "sched/sched_switch" ftrace_events: "sched/sched_waking" ftrace_events: "sched/sched_wakeup_new"
              ftrace_events: "sched/sched_process_exit" ftrace_events: "sched/sched_process_free" ftrace_events: "sched/sched_blocked_reason"
              ftrace_events: "task/task_newtask" ftrace_events: "task/task_rename" ftrace_events: "power/cpu_frequency"
              ftrace_events: "block/block_rq_issue" ftrace_events: "block/block_rq_complete" ftrace_events: "filemap/mm_filemap_add_to_page_cache"
              ftrace_events: "binder/binder_transaction" ftrace_events: "binder/binder_transaction_received"
              atrace_categories: "am" atrace_categories: "wm" atrace_categories: "gfx" atrace_categories: "view" atrace_categories: "input"
              atrace_categories: "dalvik" atrace_categories: "res" atrace_categories: "binder_driver" atrace_categories: "aidl"
              atrace_categories: "ss" atrace_categories: "hal" atrace_categories: "pm" atrace_categories: "memory" atrace_categories: "disk"
              atrace_apps: "$PACKAGE" atrace_apps: "$PACKAGE.baselineprofile"
              symbolize_ksyms: true buffer_size_kb: 16384 drain_period_ms: 200 compact_sched { enabled: true } } } }
            data_sources { config { name: "linux.process_stats" target_buffer: 1 process_stats_config { scan_all_processes_on_start: true proc_stats_poll_ms: 1000 } } }
            data_sources { config { name: "android.surfaceflinger.frametimeline" target_buffer: 0 } }
            data_sources { config { name: "android.packages_list" target_buffer: 1 } }
            data_sources { config { name: "linux.perf" target_buffer: 0 perf_event_config {
              timebase { frequency: 1000 counter: SW_CPU_CLOCK timestamp_clock: PERF_CLOCK_MONOTONIC }
              callstack_sampling { scope { target_cmdline: "$PACKAGE" } kernel_frames: true }
              ring_buffer_pages: 1024 } } }
            """
                .trimIndent()

        @JvmStatic @BeforeClass fun library() = HostileSetup.ensureLibrary()
    }
}
