#!/usr/bin/env python3
"""Renders the agent replay (index.html) as a 1080p MP4: ftern-agent-demo.mp4.

The page has a video mode (?video=1&step=N): a title card, each step of the session with a
branded top bar, and a closing card. This script screenshots every step in headless Chrome
at 1920x1080, holds each frame long enough to read it, and encodes H.264 with the ffmpeg
that the imageio-ffmpeg package bundles (no system install needed).

    .venv/bin/pip install imageio-ffmpeg
    .venv/bin/python notebooks/trial-balance/agent-demo/render_video.py

Run build_demo.py first: this script renders the index.html it writes.
"""
import json
import pathlib
import shutil
import subprocess
import sys
import tempfile

HERE = pathlib.Path(__file__).resolve().parent
OUT = HERE / "ftern-agent-demo.mp4"
CHROME_CANDIDATES = [
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/usr/bin/google-chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser",
]

# Seconds each frame stays on screen.
INTRO, OUTRO, USER, TOOL = 3.5, 5.0, 2.8, 1.5
END_OF_TURN = 1.2


def say_seconds(text):
    # Long enough to read: a base plus roughly 4 words a second, capped.
    return min(9.0, 2.2 + len(text.split()) * 0.25)


def main():
    try:
        import imageio_ffmpeg
    except ImportError:
        sys.exit("pip install imageio-ffmpeg (it bundles ffmpeg)")
    chrome = next((c for c in CHROME_CANDIDATES if pathlib.Path(c).exists()), None) or shutil.which("google-chrome")
    if not chrome:
        sys.exit("needs Google Chrome or Chromium for headless screenshots")
    session = json.loads((HERE / "session.json").read_text())

    # The page's items in order: per turn, the request, then each step.
    holds = [INTRO]
    for t in session["turns"]:
        holds.append(USER)
        for s in t["steps"]:
            holds.append(say_seconds(s["text"]) if s["kind"] == "say" else TOOL)
        holds[-1] += END_OF_TURN
    holds.append(OUTRO)

    tmp = pathlib.Path(tempfile.mkdtemp(prefix="ftern-video-"))
    page = (HERE / "index.html").resolve().as_uri()
    frames = []
    for step in range(len(holds)):
        png = tmp / f"f{step:03d}.png"
        subprocess.run([chrome, "--headless=new", "--disable-gpu", "--hide-scrollbars", "--force-dark-mode",
                        "--window-size=1280,720", "--force-device-scale-factor=1.5", "--virtual-time-budget=2500",
                        f"--screenshot={png}", f"{page}?video=1&step={step}"],
                       check=True, capture_output=True)
        frames.append(png)
        print(f"\rframe {step + 1}/{len(holds)}", end="", flush=True)
    print()

    concat = tmp / "frames.txt"
    lines = []
    for png, hold in zip(frames, holds):
        lines += [f"file '{png}'", f"duration {hold:.2f}"]
    lines.append(f"file '{frames[-1]}'")  # the concat demuxer needs the last frame twice
    concat.write_text("\n".join(lines) + "\n")
    subprocess.run([imageio_ffmpeg.get_ffmpeg_exe(), "-y", "-loglevel", "error", "-f", "concat", "-safe", "0", "-i", str(concat),
                    "-vf", "scale=1920:1080:flags=lanczos,fps=30,format=yuv420p", "-c:v", "libx264", "-preset", "slow",
                    "-crf", "20", "-movflags", "+faststart", str(OUT)], check=True)
    shutil.rmtree(tmp)
    print(f"wrote {OUT.name}: {len(frames)} frames, {sum(holds):.0f} s, {OUT.stat().st_size / 1e6:.1f} MB")


if __name__ == "__main__":
    main()
