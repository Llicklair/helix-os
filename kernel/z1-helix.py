#!/usr/bin/env python3
"""ampliacion.md, Z1: the wallpaper's helix as a picture. ui/helix.svg (the drawing, with its blurred
glow) rendered once, at its size (1600x900) and with its transparency, to ui/helix.png, which is what
the desktop paints (ui/shell.css, --helix). WebKit draws an SVG background into a new buffer each
time it paints any part of it, blur and all; a PNG is decoded once and then only copied. A tool of
the development machine: Edge (Playwright), as ui/test uses, without its GPU.

    python kernel/z1-helix.py            (writes ui/helix.png)
"""
import os
import sys

from playwright.sync_api import sync_playwright

UI = os.path.join(os.path.dirname(os.path.dirname(os.path.realpath(__file__))), "ui")


def main():
    with open(os.path.join(UI, "helix.svg"), encoding="utf-8") as f:
        svg = f.read()
    page = f"<!doctype html><html><body style='margin:0;background:transparent'>{svg}</body></html>"
    out = os.path.join(UI, "helix.png")
    with sync_playwright() as p:
        browser = p.chromium.launch(channel="msedge", args=["--disable-gpu", "--force-color-profile=srgb"])
        tab = browser.new_page(viewport={"width": 1600, "height": 900}, device_scale_factor=1)
        tab.set_content(page)
        tab.screenshot(path=out, omit_background=True, clip={"x": 0, "y": 0, "width": 1600, "height": 900})
        browser.close()
    print(f"{out}: {os.path.getsize(out)} bytes")
    return 0


if __name__ == "__main__":
    sys.exit(main())
