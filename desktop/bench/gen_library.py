#!/usr/bin/env python3
"""Generates a Spotless library (docs/library-format.md) of generated sounds for the trial's build and measurements.

Like a real one, nearly every track carries its album's 600 x 600 cover. The playlist "Everything" lists the whole
library; its first tracks are as long and as large as real songs.

usage: gen_library.py ROOT [--artists 250] [--albums 2] [--tracks 10]    needs ffmpeg on PATH
"""

import argparse
import base64
import os
import random
import struct
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor

WORDS = ["Night", "Echo", "Glass", "River", "Static", "Gold", "Velvet", "Signal", "Paper", "Neon", "Winter", "Ghost", "Orbit", "Salt", "Ember",
         "Hollow", "Silver", "Tide", "Atlas", "Mirror", "Lantern", "Cobalt", "Fever", "Dune"]
SYLLABLES = ["ka", "lo", "mi", "ra", "ve", "su", "no", "tar", "el", "quin", "dra", "fen", "os", "ly", "zé", "ö", "ber", "an", "tic", "mo"]
ID_LETTERS = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-"
COVER = 600
SHORT, LONG = (5, "32k"), (240, "128k")
LONG_TRACKS = 5
FIRST_MTIME = 1_780_000_000


def ffmpeg(*args):
    subprocess.run(["ffmpeg", "-v", "error", "-y", *args], check=True)


def picture_tag(cover):
    """Opus holds a cover as a FLAC picture block in a text tag, too long for the command line."""
    jpeg, mime = open(cover, "rb").read(), b"image/jpeg"
    block = struct.pack(">II", 3, len(mime)) + mime + struct.pack(">I", 0) + struct.pack(">IIIII", COVER, COVER, 24, 0, len(jpeg)) + jpeg
    return ";FFMETADATA1\nMETADATA_BLOCK_PICTURE=" + base64.b64encode(block).decode().replace("=", "\\=") + "\n"


def make_cover(path, seed):
    rng = random.Random(seed)
    colours = [f"0x{rng.randrange(1 << 24):06x}" for _ in range(2)]
    ffmpeg("-f", "lavfi", "-i", f"gradients=s={COVER}x{COVER}:c0={colours[0]}:c1={colours[1]}:x0=0:y0=0:x1={COVER - 1}:y1={COVER - 1}:speed=0:d=1:seed=1",
           "-vf", f"noise=alls=14:all_seed={seed}", "-frames:v", "1", "-q:v", "3", path)


def encode(job):
    path, tone, (seconds, rate), tags, cover_tag = job
    extra = ["-f", "ffmetadata", "-i", cover_tag, "-map", "0:a", "-map_metadata", "1"] if cover_tag else []
    text = [part for key, value in tags.items() for part in ("-metadata", f"{key}={value}")]
    ffmpeg("-f", "lavfi", "-i", f"sine=frequency={tone}:duration={seconds}", *extra, "-c:a", "libopus", "-b:a", rate, "-ac", "2", *text, path)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("root")
    parser.add_argument("--artists", type=int, default=250)
    parser.add_argument("--albums", type=int, default=2)
    parser.add_argument("--tracks", type=int, default=10)
    args = parser.parse_args()
    root = os.path.abspath(args.root)
    rng = random.Random(20261225)

    def phrase(most):
        return " ".join(rng.sample(WORDS, rng.randint(1, most)))

    artists = {}
    while len(artists) < args.artists:
        first, last = ("".join(rng.choice(SYLLABLES) for _ in range(2)).capitalize() for _ in range(2))
        artists[f"{first} {last}" if rng.random() < 0.6 else f"The {phrase(1)} {last}s"] = None

    with tempfile.TemporaryDirectory() as scratch, ThreadPoolExecutor() as pool:
        jobs, entries, covers = [], [], {}
        for number, (artist, side) in enumerate((a, s) for a in artists for s in range(args.albums)):
            album = f"{phrase(3)} {'II' if side else ''}".strip()
            folder = os.path.join(root, artist, album)
            os.makedirs(folder)
            tag = os.path.join(scratch, f"{number}.txt") if number % 10 != 9 else None
            if tag:
                covers[tag] = number
            for n in range(1, args.tracks + 1):
                title = phrase(4)
                source = "".join(rng.choice(ID_LETTERS) for _ in range(11))
                path = os.path.join(folder, f"{title} [{source}].opus")
                length = LONG if len(entries) < LONG_TRACKS else SHORT
                tags = {"title": title, "artist": artist, "album_artist": artist, "album": album, "track": n, "date": 1990 + number % 35}
                jobs.append((path, 110 + len(entries) % 800, length, tags, tag))
                entries.append((path, f"#EXTINF:{length[0]},{artist} - {title}\n../{os.path.relpath(path, root)}\n", FIRST_MTIME + number * 3600 + n))

        def write_tag(item):
            tag, number = item
            make_cover(tag + ".jpg", number)
            with open(tag, "w") as f:
                f.write(picture_tag(tag + ".jpg"))

        list(pool.map(write_tag, covers.items()))
        list(pool.map(encode, jobs))
    for path, _, mtime in entries:
        os.utime(path, (mtime, mtime))

    os.mkdir(os.path.join(root, "Playlists"))
    lines = [e[1] for e in entries]
    playlists = {"Everything": lines}
    for name, size in {"Liked Songs": 200, "Road Trip": 120, "Focus": 80, "Evening Mix": 45, "Rainy Days": 30}.items():
        playlists[name] = rng.sample(lines, min(size, len(lines)))
    for name, chosen in playlists.items():
        with open(os.path.join(root, "Playlists", f"{name}.m3u8"), "w") as f:
            f.write("#EXTM3U\n" + "".join(chosen))
    print(f"{len(entries)} tracks in {root}")


if __name__ == "__main__":
    main()
