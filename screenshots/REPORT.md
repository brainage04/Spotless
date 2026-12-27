# Spotless on Linux: GTK and Compose Desktop

**Keep GTK on Linux.** Compose settled 55 ms sooner with a saved index and submitted frames more regularly. It took 550 ms longer to settle on a fresh library, used twice the memory during playback and spent 2.47 times as much CPU on the same wheel input. This is a local-player comparison, not a fair test of replacing the entire desktop app.

## Results

[Raw samples](raw/results.json) and [machine, toolchain and package sizes](raw/host.log). Each cell gives the median and range of five runs. The third column of numbers isolates the JPEG cache in the same Compose build.

| Startup, seconds | GTK | Compose direct | Compose JPEG |
| --- | ---: | ---: | ---: |
| Fresh mapped | 0.879 (0.831–1.113) | 0.579 (0.571–0.627) | 0.609 (0.566–0.622) |
| Fresh first paint | 1.007 (0.946–1.166) | 0.620 (0.594–0.653) | 0.629 (0.589–0.660) |
| First index file | 0.444 (0.411–0.533) | 1.280 (1.241–1.318) | 1.316 (1.312–1.375) |
| Fresh settled | 1.024 (0.962–1.166) | 1.574 (1.521–1.627) | 1.692 (1.672–1.735) |
| Warm mapped | 0.803 (0.796–0.812) | 0.690 (0.668–0.694) | 0.696 (0.668–0.715) |
| Warm first paint | 0.852 (0.840–0.872) | 0.718 (0.709–0.731) | 0.731 (0.709–0.758) |
| Warm settled | 0.870 (0.850–0.888) | 0.815 (0.791–0.823) | 0.837 (0.805–0.846) |

| Resource | GTK | Compose direct | Compose JPEG |
| --- | ---: | ---: | ---: |
| Idle PSS, MiB | 179.1 (177.8–179.6) | 358.7 (355.2–360.1) | 387.1 (385–387.7) |
| Idle RSS, MiB | 217.2 (216.7–217.3) | 381.6 (378.1–382.9) | 409.9 (407.9–410.5) |
| Playing PSS, MiB | 202.5 (199–204) | 410.1 (405–413.2) | 448 (441.5–452.1) |
| Playing RSS, MiB | 240.3 (236.8–241.8) | 433 (427.9–436.1) | 470.9 (464.4–475) |
| Scroll CPU, seconds | 6.10 (5.84–6.29) | 15.09 (14.40–15.91) | 18.27 (17.77–18.32) |
| Sway and X server scroll CPU, seconds | 0.62 (0.60–0.64) | 0.75 (0.74–0.77) | 0.70 (0.70–0.70) |
| PSS after scroll, MiB | 219.2 (217–222.8) | 553.3 (544–557.4) | 564 (558.4–566.6) |
| Submissions/s | 49.7 (49.3–50.3) | 59.3 (59.3–59.4) | 59.4 (59.3–59.5) |
| p95 gap, ms | 40.0 (39.4–41.4) | 17.5 (17.5–17.5) | 17.4 (17.4–17.5) |
| p99 gap, ms | 47.8 (43.8–48.2) | 21.7 (20.0–22.5) | 19.9 (19.1–26.5) |
| Worst gap, ms | 50.2 (47.9–51.1) | 38.1 (35.9–44.0) | 35.5 (30.5–38.9) |

Direct decoding cut median scroll CPU by 3.18 seconds (17.4%) and playing PSS by 37.9 MiB compared with JPEG. The frame run reused each home after scrolling, so the JPEG arm had warm thumbnails.

**Use the repeat below for idle and playback CPU.** The first series started the pointer near the top for the first GTK launch of the warm runs. Scrolling left it over the list for every later launch, including all Compose launches. GTK used 3.53% CPU first and 7.33–7.60% later. Sway went from 0.20% to 3.13–3.40%. Those figures mix launch order and pointer position. Scrolling itself always used the centre of the list.

| Payload, one build | GTK | Compose |
| --- | ---: | ---: |
| Installed, bytes | 9,830,600 | 217,776,749 |
| Compressed, bytes | 4,244,008 | 77,548,265 |

The reserved i3-12100F had eight logical CPUs. Load averaged 11.68 over the minute after building and generating the fixture. At the start of the 15 warm runs it ranged from 0.34 to 6.05. All 45 launches exited normally. All 15 playback checks found the generated track “Fever” at 19.46–19.97 seconds and passed the media controls.

## Repeat with the pointer reset

[Five more rounds](neutral/results.json) on [the same machine](neutral/host.log) placed the pointer at (640, 2) before **every** launch. GTK used less CPU during playback here. The repeat did not isolate hover effects or measure battery life. It used `1e148ad6e7982d8bf559f66ba6d9dfc7d2119b6e`, including the locale and file access fixes. Do not pool the two series.

| Median (range), five runs | GTK | Compose direct | Compose JPEG |
| --- | ---: | ---: | ---: |
| Idle CPU, % of one core | 0.4 (0.3–0.4) | 0.1 (0–0.1) | 0.1 (0–0.2) |
| Playing CPU, % of one core | 3.47 (3.47–3.53) | 4.20 (3.80–4.47) | 4.13 (3.93–4.27) |
| Playing PSS, MiB | 199.7 (199.4–204.2) | 400.0 (395.7–420.6) | 441.3 (438.1–443.6) |
| Fresh settled, seconds | 0.999 (0.952–1.145) | 1.633 (1.589–1.691) | 1.716 (1.656–1.765) |
| Warm settled, seconds | 0.876 (0.836–0.883) | 0.795 (0.792–0.834) | 0.801 (0.791–0.816) |
| Scroll CPU, seconds | 5.84 (5.62–6.19) | 15.40 (14.16–15.99) | 18.63 (18.09–19.24) |
| Submissions/s | 49.8 (49.0–51.1) | 59.4 (59.3–59.5) | 59.4 (59.3–59.5) |

Load ranged from 0.17 to 6.32 at the warm launches. All 45 launches exited normally. All 15 playback runs passed the sound, track, artwork and media checks. `bench-lint` reported no findings for the repeat.

```sh
nomad-heavy --host server2 --host-reason 'Repeat balanced pointer runs on same reserved GPU for playback CPU' \
  --mem 40G --label spotless-fair-neutral --checkout . --fetch desktop/neutral-out -- \
  nix develop -c desktop/bench/run.sh desktop/neutral-out --rounds 5
```

## What the windows showed

GTK is on the left and Compose on the right. Both show the same 5,000-song playlist and the same playback position.

![Playing Fever in Everything](playing.png)

[Home](start.png) · [Queue](queue.png) · [Settings](settings.png) · [After 300 wheel clicks](scrolled.png)

The scroll ends near GTK row 395 and a different artist in Compose. The CPU figures answer how much work each app did for that gesture, not how much work it did per song. GTK has a bottom player. Compose draws a larger side player and exposes fewer library columns.

## Feature parity

The test compares the local music player. It cannot establish full desktop parity. In particular, a Compose user still needs GTK to set up sync or run the download worker.

| Task | GTK on `9248af1` | Compose trial |
| --- | --- | --- |
| Load a library | Rust scanner and JSON cache | Android scanner and binary index, with Rust reading tags |
| Browse albums, artists and playlists | GTK pages, playlist editor | Android Home, Library and detail screens, playlist editor and dialogs |
| Search | Search entry and Ctrl+F | Android search page and index. Ctrl+F did not open it in the keyboard probe. |
| Play and seek | libmpv and MPRIS | Same `player.rs`, `mpv.rs` and `mpris.rs` through `spotless-embed` and Java FFM |
| Queue | GTK queue panel | Android queue panel, Rust queue and saved position |
| Settings | Folder chooser, rescan, sync, downloader and device information | Absolute folder path for this session, library counts, rescan and volume. No chooser, sync assistant or downloader switch. |
| Desktop integration | GTK window | AWT window and an additional tray icon |

The Compose build takes its shared files from [the Android source list](../desktop/build.gradle.kts). [Issue 15](https://github.com/brainage04/Spotless/issues/15) described the old trial. Its branch and `screenshots/REPORT.md` were absent from the fetched history. Commit `4161ad6c8155c05c2fcbe0235dd7a853bb0fe036` was still available by SHA. The retest reuses its bindings and harness, not its measurements. It retains the current Android saved screens, dialogs and typed text.

## Display and accessibility

Sway reported [GTK](raw/gtk-window.json) as `xdg_shell` and [Compose](raw/compose-window.json) as `xwayland` in the same session. The tables measure those paths. They do not isolate XWayland overhead or establish that native Wayland is impossible for Compose. There was no native Compose window in this run.

The [first keyboard attempt](search.png) dropped the initial letter in GTK and left Compose on Settings. The separate accessibility probe on `d724a81841` used 200 generated tracks (`gen_library.py --artists 10`) and `limits.py --access-only`. It held a single virtual keyboard open for Ctrl+F and typing `night`. GTK showed results. Compose stayed on Settings again. This does not distinguish a shortcut failure from XWayland input delivery. No successful keyboard search in Compose.

![Keyboard search on the smaller fixture](access/search.png)

[GTK](access/gtk-atspi.txt) exposed an application, a window named for the current track and an action named Home. Several cached objects had empty names. [Compose](access/compose-atspi.txt) registered as `spotless-compose` with role `application` but returned no children before or after Tab. The first probe tried the optional cache interface and got `UnknownMethod` after all timings completed. The second queried the accessible tree directly. Neither probe established where Tab moved focus. No screen reader test.

## Method

The first series used `b48653cb1293fd92c18b035d55c021736bc7d2bc`. Its GTK app's source is unchanged from `9248af1389cffa81e1d14ceb2b700eb3d2530cb4`. The trial adds a Rust library to the workspace, so both binaries use the same release build of the player. Run from the repo root:

```sh
nomad-heavy --host server2 --host-reason 'Exclusive GPU retest: first shared run had load 27.40 on 8 CPUs' \
  --mem 40G --label spotless-fair-measure --checkout . --fetch desktop/final-out -- \
  nix develop -c desktop/bench/run.sh desktop/final-out --rounds 5
```

[Build](../desktop/build.sh) uses Cargo `--locked --release`, thin LTO, four codegen units and stripped symbols. [Compose](../desktop/build.gradle.kts) uses Kotlin 2.5.0, CMP 1.13.0, Gradle 9.9.4, JDK 25, ProGuard, `AotMode.AotPrebuild`, SerialGC, `-Xmx256m -Xss512k -XX:ReservedCodeCacheSize=48m` and Skiko OpenGL. The build trains on a separate 100-track library. The launcher uses a manifest classpath like AndroidAppTemplate after the original AOT build exited 139.

[Fixture](../desktop/bench/gen_library.py): FFmpeg generated 5,000 stereo Opus tones, 250 artists, 500 albums and six playlists. Nine out of ten albums have embedded 600 px art. Both apps use the same files under `/tmp`. No real library, sync, downloads or setup wizard. [Session](../desktop/bench/session.py): private D-Bus, headless Sway at 1280 × 820, 60 Hz, scale 1, GLES2 and a PipeWire null sink. No tray host or accessibility service during timing. The [driver](../desktop/bench/bench.py) alternates and rotates the order of GTK, Compose and Compose with `SPOTLESS_BENCH_JPEG=1`. Each has its own home per round.

- **Fresh** starts with no app index. The scanner marker is the first observation of the file, not proof the last byte reached disk. **Warm** starts a new process with that round's saved index. Neither flushes the OS page cache.

- **Mapped** means Sway's new-window event. **First paint** means the first Grim sample with more than 0.2% of colour bytes at least 70. This can include window chrome. **Settled** is the last changed screenshot before 1.5 seconds without a change. Sampling adds overhead and can miss short frames.

- **CPU** counts user and system time for the app process tree, excluding Sway and the audio server. One core is 100%. Memory sums `/proc` rollups. PSS apportions shared pages, RSS counts them in full. After five seconds at Home, the driver measures ten idle seconds. It opens Everything, starts playback, waits five seconds and measures fifteen more. It checks the uncorked sink, advancing position, artwork, Next and Pause over MPRIS.

- **Scroll** counts CPU through 300 wheel clicks at 30 per second, including pointer setup, screenshots and a one-second tail. Equal input does not guarantee equal distance. A separate launch records the busiest surface's Wayland commits. These are submissions, not proof of presented frames. On XWayland they include the bridge. Long gaps indicate uneven delivery, not a count of missed refreshes.

- **Size** compares the installed app payload and the same payload as `tar | gzip -n`. GTK uses system libraries. Compose bundles its runtime, AOT cache and native bridge. Neither includes system dependencies, package-manager metadata or an offline dependency closure.

## What changed

The initial trial (`c5180a4`) updated the entire player screen on position changes. `fdef52e` isolates the slider and elapsed label in `SeekBar` and publishes position only when the displayed second changes. The visible clock still advances. The player sends position separately from queue changes ([bridge](../linux/crates/spotless-embed/src/app.rs#L125)). The runtime counter measures changes across running recomposers, not GPU draws or individual functions.

The trial compares decoding covers directly into memory with writing and decoding the Android JPEG cache. Both variants use the same release binary and seek handling. Android retains its disk cache. The [thread profiler](../desktop/bench/limits.py) reads live threads separately, so it can miss threads that already exited. It does not attribute all background work to decoding.

GTK already removes the 500 ms timer when playback stops ([player.rs](../linux/crates/spotless/src/player.rs#L674)). No GTK fix or before/after speedup claim. The preliminary shared-host run started at load 27.40 on eight logical CPUs. Its [profile](diagnostic/limits.json) showed 0.01 CPU seconds in ten idle seconds, 2.62 on the main thread and 1.11 across the cover workers in the first scroll. Compose spent 9.46 on background workers and 4.52 on the AWT event thread. The [counter](diagnostic/compose.log) stayed at 2 while idle and went from 24 to 84 in 30 seconds of playback. These observations motivated the changes. Do not compare those timings to the reserved run.

The [reserved profile](raw/limits.json) found GTK spent 3.59 CPU seconds on its main thread and 1.48 on cover workers out of 5.32 seconds scrolling during playback. Compose spent 4.85 on AWT, 4.48 on background workers and 4.59 compiling out of 14.84 seconds. No single cover change accounts for the gap. The [Compose counter](raw/compose.log) stayed at 2 through idle and advanced from 16 to 46 during 30 seconds with elapsed time visible. This measures aggregate changes, not a trace of every composable. There is no controlled before/after result for the seek change alone.

[Build and probe log](raw/build-and-probe.log): the AOT task produced a 55,816,192-byte cache. The run did not trace cache hits. GTK reported suboptimal Vulkan swapchain warnings, and Compose reported no tray watcher. Neither stopped playback. `bench-lint --results screenshots/raw/results.json` accepted the samples. Checking `linux/Cargo.toml` separately flags strip and unwind. `CARGO_PROFILE_RELEASE_STRIP=symbols` and `file` in the host log establish actual stripping. Keep unwind in both arms: [guarded](../linux/crates/spotless-core/src/library.rs#L195) catches parser panics on damaged files. Aborting would change behaviour.

## Before a port

Keep the trial isolated. Use generated files and private XDG directories, as the harness does. The embedded player uses GTK's queue location outside the sandbox. The trial does not wait for pending playlist writes on immediate exit. Do not use it on a real library.

Retest with equal rows traversed, compare actual presentation on the same display backend, and profile AWT layout and compilation separately. Resolve the desktop integration gaps, including sync, downloads, keyboard focus and accessible controls. Verify multiple library roots, folder art, saved state and quitting during edits before reconsidering a port.

The first series predates the review fixes. `1ffb37ac90` moves numeric locale setup out of the shared player into GTK startup, confines bridge reads to the library directory and accounts for folder art and changed cover bytes. A [single smoke round](smoke/results.json) verified media controls after those changes. `d724a81841` also sets the numeric locale before the embedded player starts. The accessibility run used that release. Neither the smoke nor the accessibility run contributes to the performance tables. `d34cee2e1b` shares startup with GTK's GUI tests and makes them reject unavailable playback. Seeking with a decimal comma locale remains untested.

## Release checks

F-1288: not touched. The 58 minutes referred to summed work across 16 parallel checks, not app startup. The earlier investigation recorded 13 minutes elapsed. This branch changes no release checks.
