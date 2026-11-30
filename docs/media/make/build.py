import asyncio
import base64
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from playwright.async_api import async_playwright

HERE = Path(__file__).parent
OUT = HERE.parent / "hero.gif"
W, H, LENGTH_MS, FPS = 1208, 648, 14500, 20


async def record(tmp: Path) -> list[tuple[Path, float]]:
    """Plays hero.html in headless Chromium and saves every screencast frame as a lossless PNG with its timestamp."""
    frames: list[tuple[Path, float]] = []
    async with async_playwright() as pw:
        browser = await pw.chromium.launch()
        page = await browser.new_page(viewport={"width": W, "height": H})
        await page.goto((HERE / "hero.html").as_uri() + "?rec")
        await page.wait_for_timeout(500)
        cdp = await page.context.new_cdp_session(page)

        async def on_frame(ev: dict) -> None:
            """Stores one frame and acknowledges it so Chromium sends the next."""
            f = tmp / f"{len(frames):05d}.png"
            f.write_bytes(base64.b64decode(ev["data"]))
            frames.append((f, ev["metadata"]["timestamp"]))
            await cdp.send("Page.screencastFrameAck", {"sessionId": ev["sessionId"]})

        cdp.on("Page.screencastFrame", on_frame)
        await cdp.send("Page.startScreencast", {"format": "png", "maxWidth": W, "maxHeight": H})
        await page.wait_for_timeout(300)
        start = time.time()
        await page.evaluate("play()")
        await page.wait_for_timeout(LENGTH_MS)
        await cdp.send("Page.stopScreencast")
        last = tmp / "last.png"
        await page.screenshot(path=str(last))
        frames.append((last, frames[-1][1] + 0.5))
        await browser.close()
    return [(f, t - start) for f, t in frames]


def to_gif(frames: list[tuple[Path, float]], tmp: Path) -> None:
    """Turns timestamped frames into a looping GIF with one shared palette (ffmpeg palettegen + paletteuse)."""
    assert len(frames) > 50, f"only {len(frames)} frames captured"
    seq = tmp / "seq"
    seq.mkdir()
    k = 0
    for i in range(LENGTH_MS * FPS // 1000):
        while k + 1 < len(frames) and frames[k + 1][1] <= i / FPS:
            k += 1
        (seq / f"{i:05d}.png").symlink_to(frames[k][0])
    pal = tmp / "pal.png"
    vf = f"scale={W}:-1:flags=lanczos"
    src = ["-framerate", str(FPS), "-i", str(seq / "%05d.png")]
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", *src, "-vf", f"{vf},palettegen=max_colors=192:stats_mode=full", str(pal)], check=True)
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", *src, "-i", str(pal), "-lavfi",
                    f"{vf}[x];[x][1:v]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle", "-loop", "0", str(OUT)], check=True)


def main() -> None:
    """Rebuilds docs/media/hero.gif: python3 docs/media/make/build.py (needs Python Playwright with Chromium, and ffmpeg)."""
    tmp = Path(tempfile.mkdtemp(prefix="anyhandoff-media-"))
    try:
        frames = asyncio.run(record(tmp))
        to_gif(frames, tmp)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    print(OUT, f"{len(frames)} frames", f"{OUT.stat().st_size / 1e6:.2f} MB")


if __name__ == "__main__":
    sys.exit(main())
