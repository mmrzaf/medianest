#!/usr/bin/env python3
"""Checks an unpacked release archive on a system without GStreamer or
libheif: its media helper must decode a HEIC photo and a frame of a video
with what the archive carries.

Usage: check-archive.py PROGRAM FIXTURES
  PROGRAM   what starts MediaNest: the launcher on Linux, medianest.exe on Windows
  FIXTURES  crates/medianest-media/tests/fixtures
"""

import json
import os
import subprocess
import sys

HELPER_FLAG = "--medianest-media-worker"


def path_bytes(path):
    return list(os.path.abspath(path).encode("utf-8"))


def ask(helper, request):
    helper.stdin.write((json.dumps(request) + "\n").encode("utf-8"))
    helper.stdin.flush()
    header = json.loads(helper.stdout.readline())
    if "Failed" in header:
        sys.exit(f"the helper failed: {header['Failed']}")
    sizes = header["Images"]
    for width, height in sizes:
        pixels = helper.stdout.read(width * height * 4)
        if len(pixels) != width * height * 4 or not any(pixels):
            sys.exit("the helper sent an empty picture")
    return sizes


def main():
    program, fixtures = sys.argv[1], sys.argv[2]
    helper = subprocess.Popen(
        [program, HELPER_FLAG], stdin=subprocess.PIPE, stdout=subprocess.PIPE
    )
    photo = ask(
        helper,
        {
            "DecodeHeif": {
                "path": path_bytes(os.path.join(fixtures, "rotated.heic")),
                "size": {"LongSide": 64},
            }
        },
    )
    frames = ask(
        helper,
        {
            "VideoFrames": {
                "path": path_bytes(os.path.join(fixtures, "clip.mp4")),
                "times_ms": [500],
                "max_edge": 64,
            }
        },
    )
    helper.stdin.close()
    if helper.wait(timeout=30) != 0:
        sys.exit(f"the helper exited with {helper.returncode}")
    print(f"HEIC decoded at {photo[0]}, video frame at {frames[0]}")


if __name__ == "__main__":
    main()
