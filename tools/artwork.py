#!/usr/bin/env python3
"""Draws the icon theme, the cursors, the wallpapers and the boot splash.

  tools/dev tools/artwork.py [icons] [cursors] [wallpapers] [plymouth]

Without a name it draws everything. The results are kept in data/. ImageMagick
turns the drawings into pixels; the icons are plain SVG files.
"""
import math
import random
import re
import shutil
import struct
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DATA = ROOT / "data"
# rde-common/src/look.rs replaces these two by the accent colour.
FRONT, BACK = "#c8553d", "#a0412d"
RUST, OCHRE, GREEN, TEAL = "#c8553d", "#d9912b", "#4f8a4c", "#2d8a86"
BLUE, PURPLE, SLATE, PINK = "#4a83b0", "#8159b8", "#4d5861", "#b8567f"


def pixels(svg, width, height, kind="RGBA", *options):
    """Draws an SVG text with ImageMagick and returns the bytes."""
    command = ["magick", "-background", "none", "svg:-", "-depth", "8",
               "-resize", f"{width}x{height}!", *options, f"{kind}:-"]
    return subprocess.run(command, input=svg.encode(), stdout=subprocess.PIPE, check=True).stdout


# --- Icons ---

GLYPHS = dict(re.findall(r'<string> ([\w-]+): "([^"]+)"',
                         (ROOT / "crates/rde-ui/ui/icons.slint").read_text()))
GLYPHS |= {
    "calculator": "M6 3H18V21H6Z M9 7H15 M9 12H9.1 M12 12H12.1 M15 12H15.1 M9 16.5H9.1 M12 16.5H12.1 M15 16.5H15.1",
    "pen": "M5 19L6 15L16 5L19 8L9 18Z M13 20H20",
    "omega": "M5 19H9.5C6 16 5.5 13 5.5 11A6.5 6 0 0 1 18.5 11C18.5 13 18 16 14.5 19H19",
    "bag": "M5 8H19L20 20H4Z M9 8V7A3 3 0 0 1 15 7V8",
    "mail": "M3 6H21V18H3Z M3 7L12 13L21 7",
    "users": "M9 5A3.5 3.5 0 1 0 9 12A3.5 3.5 0 1 0 9 5 M3 20A6 6 0 0 1 15 20 M16 6A3 3 0 0 1 16 12 M17.5 15A5.5 5.5 0 0 1 21 20",
    "calendar": "M4 6H20V20H4Z M4 10H20 M8 3V7 M16 3V7",
    "help": "M8.5 9A3.5 3.5 0 1 1 13 12.3C12 12.8 12 13.5 12 14.5 M12 18V18.1",
    "game": "M7 8H17A4 5 0 0 1 20 17L17 15H7L4 17A4 5 0 0 1 7 8 M8 10V13 M6.5 11.5H9.5 M15.5 11.5H15.6",
    "code": "M9 7L4 12L9 17 M15 7L20 12L15 17",
    "brush": "M19 4L10 13 M10 13C7 12 6 15 6 16C6 18 5 19 4 19C8 21 12 18 11 14Z",
    "play": "M8 5L19 12L8 19Z",
    "sheet": "M4 5H20V19H4Z M4 10H20 M4 14.5H20 M10 5V19",
    "slides": "M4 5H20V16H4Z M12 16V20 M8 20H16 M8 12L11 9L13 11L16 8",
    "font": "M6 19L12 5L18 19 M8 14.5H16",
    "gear": "M12 8.5A3.5 3.5 0 1 0 12 15.5A3.5 3.5 0 1 0 12 8.5 M12 3V6 M12 18V21 M3 12H6 M18 12H21 M5.6 5.6L7.8 7.8 M16.2 16.2L18.4 18.4 M5.6 18.4L7.8 16.2 M16.2 7.8L18.4 5.6",
    "printer": "M7 9V4H17V9 M4 9H20V17H4Z M7 14H17V20H7Z",
    "phone": "M7 3H17V21H7Z M11 18H13",
    "mouse": "M12 3A5 5 0 0 1 17 8V16A5 5 0 0 1 7 16V8A5 5 0 0 1 12 3 M12 7V10",
    "headphones": "M4 15V12A8 8 0 0 1 20 12V15 M4 14H7V20H4Z M17 14H20V20H17Z",
    "disc": "M12 3A9 9 0 1 0 12 21A9 9 0 1 0 12 3 M12 10A2 2 0 1 0 12 14A2 2 0 1 0 12 10",
    "usb": "M8 9H16V21H8Z M9.5 9V3H14.5V9",
    "plug": "M4 5H20V15H14V19H10V15H4Z M8 9V11 M12 9V11 M16 9V11",
    "chip": "M4 8H20V18H4Z M8 8V5 M12 8V5 M16 8V5",
    "more": "M6 12H6.1 M12 12H12.1 M18 12H18.1",
    "world": GLYPHS["language"],
    "share": "M7 12L17 6 M7 12L17 18 M7 10A2 2 0 1 0 7 14A2 2 0 1 0 7 10 M17 4A2 2 0 1 0 17 8A2 2 0 1 0 17 4 M17 16A2 2 0 1 0 17 20A2 2 0 1 0 17 16",
    "stamp": "M6 4H15L18 7V20H6Z M9 12H15 M9 16H15",
    "download": "M12 4V15 M7 10L12 15L17 10 M5 19H19",
}


def glyph(name, x, y, size, ink="#fff", weight=2.0):
    """A line drawing from the 24 by 24 grid, `size` wide."""
    scale = size / 24
    return (f'<path transform="translate({x:g} {y:g}) scale({scale:.4g})" d="{GLYPHS[name]}" fill="none" '
            f'stroke="{ink}" stroke-width="{weight / scale:.3g}" stroke-linecap="round" stroke-linejoin="round"/>')


def svg(body, size=48, view=48):
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" '
            f'viewBox="0 0 {view} {view}">{body}</svg>\n')


def shade(color, factor):
    """Darker below 1, lighter above."""
    parts = [int(color[i:i + 2], 16) for i in (1, 3, 5)]
    if factor <= 1:
        parts = [int(p * factor) for p in parts]
    else:
        parts = [int(p + (255 - p) * (factor - 1)) for p in parts]
    return "#%02x%02x%02x" % tuple(parts)


def tile(color, name):
    return svg(f'<rect x="3" y="4" width="42" height="41" rx="10" fill="{shade(color, 0.78)}"/>'
               f'<rect x="3" y="3" width="42" height="40" rx="10" fill="{color}"/>' + glyph(name, 11, 10, 26, weight=2.8))


def folder(name=None, opened=False):
    front = ('<path d="M9 20H45L40 41H4Z" fill="%s"/>' if opened else
             '<path d="M4 17H44V38A3 3 0 0 1 41 41H7A3 3 0 0 1 4 38Z" fill="%s"/>') % FRONT
    return svg(f'<path d="M4 11A3 3 0 0 1 7 8H17L21 12H41A3 3 0 0 1 44 15V38H4Z" fill="{BACK}"/>'
               '<path d="M8 14H40V22H8Z" fill="#fff" opacity=".85"/>' + front
               + (glyph(name, 15.5, 20.5, 17, weight=2.2) if name else ""))


def page(name, color, letters=None):
    mark = glyph(name, 13.5, 19, 21, color, 2.2) if name else ""
    if letters:
        mark = (f'<rect x="4" y="24" width="28" height="13" rx="3" fill="{color}"/>'
                f'<g transform="translate(7.5 26.7)" fill="none" stroke="#fff" stroke-width="1.8" stroke-linecap="round" '
                f'stroke-linejoin="round">{letters}</g>')
    return svg('<path d="M12 3H30L40 13V42A3 3 0 0 1 37 45H12A3 3 0 0 1 9 42V6A3 3 0 0 1 12 3Z" fill="#c3cad0"/>'
               '<path d="M12 3H30L40 13V41A3 3 0 0 1 37 44H12A3 3 0 0 1 9 41V6A3 3 0 0 1 12 3Z" fill="#f4f6f7"/>'
               '<path d="M30 3L40 13H32A2 2 0 0 1 30 11Z" fill="#c3cad0"/>' + mark)


PDF = '<path d="M0 8V0H2.5A2 2 0 0 1 2.5 4.3H0M7.5 0V8H9A4 4 0 0 0 9 0ZM15.5 8V0H20M15.5 4H19"/>'


def disk(color, detail):
    return svg(f'<path d="M10 9H38L44 28V37A3 3 0 0 1 41 40H7A3 3 0 0 1 4 37V28Z" fill="{shade(color, 1.35)}"/>'
               f'<path d="M4 27H44V37A3 3 0 0 1 41 40H7A3 3 0 0 1 4 37Z" fill="{color}"/>' + detail)


def screen(extra=""):
    return svg('<path d="M20 34H28L30 41H18Z" fill="#8c969d"/><rect x="13" y="40" width="22" height="3" rx="1.5" fill="#6b7278"/>'
               f'<rect x="3" y="6" width="42" height="30" rx="3" fill="{SLATE}"/>'
               f'<rect x="6" y="9" width="36" height="24" rx="1" fill="{BLUE}"/>' + extra)


def trash(full):
    paper = ('<path d="M14 14L18 5L26 9L31 4L35 14Z" fill="#f4f6f7"/><path d="M18 5L26 9L23 14H14Z" fill="#c3cad0"/>'
             if full else "")
    return svg(paper + f'<path d="M10 14H38L35.5 42A3 3 0 0 1 32.5 45H15.5A3 3 0 0 1 12.5 42Z" fill="#6b7278"/>'
               '<path d="M19 20V39M24 20V39M29 20V39" stroke="#f4f6f7" stroke-width="2" stroke-linecap="round" opacity=".6"/>'
               f'<rect x="7" y="11" width="34" height="5" rx="2.5" fill="{SLATE}"/>')


def icon_theme():
    apps = {
        "rde-files": (OCHRE, "folder"), "rde-terminal": (SLATE, "program"), "rde-settings": (BLUE, "settings"),
        "rde-calculator": (TEAL, "calculator"), "rde-editor": (RUST, "pen"), "rde-viewer": (GREEN, "image"),
        "rde-characters": (PURPLE, "omega"), "rde-keyboard": (SLATE, "keyboard"), "rde-software": (PINK, "bag"),
        "rde-screenshot": (PURPLE, "camera"), "rde-magnifier": (TEAL, "zoom-in"), "rde-logs": (SLATE, "list"),
        "rde-services": (GREEN, "gear"), "rde-video": (PURPLE, "play"),
    }
    # Names other programs use for the same things.
    apps |= {
        "system-file-manager": apps["rde-files"], "utilities-terminal": apps["rde-terminal"],
        "accessories-calculator": apps["rde-calculator"], "accessories-text-editor": apps["rde-editor"],
        "image-viewer": apps["rde-viewer"], "accessories-character-map": apps["rde-characters"],
        "preferences-desktop-keyboard": apps["rde-keyboard"], "system-software-install": apps["rde-software"],
        "web-browser": (BLUE, "world"), "internet-mail": (TEAL, "mail"), "multimedia-player": apps["rde-video"],
        "help-browser": (BLUE, "help"), "system-users": (GREEN, "users"), "office-calendar": (RUST, "calendar"),
        "preferences-desktop-wallpaper": (GREEN, "image"), "preferences-desktop-display": (BLUE, "display"),
        "preferences-desktop-sound": (OCHRE, "volume"), "preferences-desktop-locale": (TEAL, "world"),
        "preferences-desktop-theme": (PINK, "palette"), "preferences-system-time": (SLATE, "clock"),
        "system-search": (SLATE, "search"),
    }
    categories = {
        "applications-accessories": (TEAL, "calculator"), "applications-development": (SLATE, "code"),
        "applications-games": (PURPLE, "game"), "applications-graphics": (PINK, "brush"),
        "applications-internet": (BLUE, "world"), "applications-multimedia": (OCHRE, "audio"),
        "applications-office": (RUST, "stamp"), "applications-system": (SLATE, "gear"),
        "applications-other": (GREEN, "more"), "preferences-desktop": (BLUE, "settings"),
        "preferences-system": (BLUE, "settings"),
    }
    places = {
        "folder": folder(), "folder-open": folder(opened=True), "folder-desktop": folder("display"),
        "folder-documents": folder("text"), "folder-download": folder("download"), "folder-music": folder("audio"),
        "folder-pictures": folder("image"), "folder-videos": folder("video"), "folder-publicshare": folder("share"),
        "folder-templates": folder("stamp"), "folder-remote": folder("world"), "user-home": folder("home"),
        "user-desktop": folder("display"), "user-trash": trash(False), "user-trash-full": trash(True),
        "network-workgroup": folder("world"),
    }
    types = {
        "text-x-generic": page("text", SLATE), "text-x-script": page("program", SLATE), "text-html": page("world", BLUE),
        "image-x-generic": page("image", GREEN), "audio-x-generic": page("audio", OCHRE),
        "video-x-generic": page("video", PURPLE), "package-x-generic": page("archive", "#94672f"),
        "application-x-executable": page("gear", SLATE), "application-x-generic": page(None, SLATE),
        "unknown": page("help", "#8c969d"), "application-pdf": page(None, "#c0392b", PDF),
        "x-office-document": page("text", BLUE), "x-office-spreadsheet": page("sheet", GREEN),
        "x-office-presentation": page("slides", RUST), "x-office-calendar": page("calendar", RUST),
        "font-x-generic": page("font", PURPLE),
    }
    lamp = f'<circle cx="37" cy="34" r="2.2" fill="{GREEN}"/>'
    devices = {
        "computer": screen(), "video-display": screen(),
        "drive-harddisk": disk("#8c969d", lamp), "drive-removable-media": disk(TEAL, lamp + glyph("eject", 17, 11, 14, "#fff", 2)),
        "drive-optical": disk("#8c969d", '<path d="M10 34H28" stroke="#fff" stroke-width="2.4" stroke-linecap="round"/>' + lamp),
        "media-optical": tile("#8c969d", "disc"), "media-flash": tile(TEAL, "usb"), "camera-photo": tile(SLATE, "camera"),
        "phone": tile(SLATE, "phone"), "printer": tile("#8c969d", "printer"), "input-mouse": tile("#8c969d", "mouse"),
        "input-keyboard": tile(SLATE, "keyboard"), "audio-card": tile(OCHRE, "chip"),
        "audio-headphones": tile(OCHRE, "headphones"), "battery": tile(GREEN, "battery"),
        "network-wired": tile(BLUE, "plug"), "network-wireless": tile(BLUE, "wifi"),
    }
    groups = {
        "apps": ("Applications", {name: tile(*look) for name, look in apps.items()}),
        "categories": ("Categories", {name: tile(*look) for name, look in categories.items()}),
        "places": ("Places", places), "mimetypes": ("MimeTypes", types), "devices": ("Devices", devices),
    }
    theme = DATA / "icons/RDE"
    shutil.rmtree(theme, ignore_errors=True)
    index = ["[Icon Theme]", "Name=RDE", "Comment=Icons of Rusted DE", "Inherits=Adwaita,hicolor",
             "Example=folder", "Directories=" + ",".join(f"scalable/{g}" for g in groups), ""]
    count = 0
    for group, (context, pictures) in groups.items():
        path = theme / "scalable" / group
        path.mkdir(parents=True)
        index += [f"[scalable/{group}]", f"Context={context}", "Size=48", "MinSize=16", "MaxSize=256", "Type=Scalable", ""]
        for name, picture in pictures.items():
            (path / f"{name}.svg").write_text(picture)
            count += 1
    (theme / "index.theme").write_text("\n".join(index))
    print(f"{count} icons")


# --- Cursors: drawn on a 32 by 32 grid in dark with a light edge ---

INK, EDGE = "#1d2124", "#ffffff"
ARROW = "M5 3V24L10.2 19.2L13.6 27L17.6 25.3L14.2 17.6H21.4Z"
HAND = ("M11 15V6.2A2 2 0 0 1 15 6.2V12.5A2 2 0 0 1 18.8 13A2 2 0 0 1 22.5 14A1.9 1.9 0 0 1 26 15.2V20"
        "C26 25 23.5 28.5 18.5 28.5C14.5 28.5 12.8 26.8 11 24L6.6 17.6A2 2 0 0 1 9.8 15.2Z")
FIST = ("M9 17V13.5A2 2 0 0 1 12.8 12.6A2 2 0 0 1 16.4 12.4A2 2 0 0 1 20.2 12.8A2 2 0 0 1 24 14V20"
        "C24 25 21.5 27.5 17 27.5C12.5 27.5 9.5 25 8 21.5L7 19A2 2 0 0 1 9 17Z")
PALM = ("M10.5 17V9A1.8 1.8 0 0 1 14 9V6.5A1.8 1.8 0 0 1 17.6 6.5V8A1.8 1.8 0 0 1 21.2 8V11A1.8 1.8 0 0 1 24.8 11V20"
        "C24.8 25 22 28.5 17 28.5C12.5 28.5 10.8 26.5 8.8 23.5L5.6 18.6A1.9 1.9 0 0 1 8.8 16.6Z")


def solid(path):
    return (f'<path d="{path}" fill="{INK}" stroke="{EDGE}" stroke-width="3" stroke-linejoin="round"/>'
            f'<path d="{path}" fill="{INK}"/>')


def lines(path, width=2.4, cap="round"):
    common = f'd="{path}" fill="none" stroke-linecap="{cap}" stroke-linejoin="round"'
    return f'<path {common} stroke="{EDGE}" stroke-width="{width + 2.8}"/><path {common} stroke="{INK}" stroke-width="{width}"/>'


def turned(body, angle):
    return f'<g transform="rotate({angle} 16 16)">{body}</g>'


def ring(x, y, radius, turn, width=3):
    """A circle with a bright part that runs around."""
    length = 2 * math.pi * radius
    return (f'<circle cx="{x}" cy="{y}" r="{radius}" fill="{EDGE}" stroke="{EDGE}" stroke-width="{width + 2.6}"/>'
            f'<circle cx="{x}" cy="{y}" r="{radius}" fill="{EDGE}" stroke="#b9c1c7" stroke-width="{width}"/>'
            f'<circle cx="{x}" cy="{y}" r="{radius}" fill="none" stroke="{RUST}" stroke-width="{width}" stroke-linecap="round" '
            f'stroke-dasharray="{length * 0.3:.2f} {length:.2f}" transform="rotate({turn} {x} {y})"/>')


def badge(sign, color=INK):
    return (f'<circle cx="23" cy="23" r="6.5" fill="{color}" stroke="{EDGE}" stroke-width="1.6"/>'
            f'<path d="{sign}" fill="none" stroke="{EDGE}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>')


BOTH_WAYS = "M4 16L10 10V14H22V10L28 16L22 22V18H10V22Z"
SPLIT = lines("M13.5 5V27M18.5 5V27", 1.8) + solid("M3 16L9 11V21Z") + solid("M29 16L23 11V21Z")
FOUR_WAYS = ("M16 3L20.5 8H17.6V14.4H24V11.5L29 16L24 20.5V17.6H17.6V24H20.5L16 29L11.5 24H14.4V17.6H8V20.5L3 16"
             "L8 11.5V14.4H14.4V8H11.5Z")
FRAMES = 12


def cursors():
    lens = lines("M13.5 6A7.5 7.5 0 1 0 13.5 21A7.5 7.5 0 1 0 13.5 6 M19 19L26 26", 2.6)
    # name: (pictures, hot spot, other names including those of X11)
    shapes = {
        "default": ([solid(ARROW)], (5, 3), "left_ptr arrow top_left_arrow"),
        "pointer": ([solid(HAND)], (13, 4), "hand1 hand2 pointing_hand"),
        "text": ([lines("M12 5C14.5 5 16 6 16 7.5V24.5C16 26 14.5 27 12 27 M20 5C17.5 5 16 6 16 7.5 M20 27C17.5 27 16 26 16 24.5", 1.9)],
                 (16, 16), "xterm ibeam"),
        "vertical-text": ([turned(lines("M12 5C14.5 5 16 6 16 7.5V24.5C16 26 14.5 27 12 27 M20 5C17.5 5 16 6 16 7.5 M20 27C17.5 27 16 26 16 24.5", 1.9), 90)],
                          (16, 16), ""),
        "wait": ([ring(16, 16, 9, i * 360 / FRAMES, 4) for i in range(FRAMES)], (16, 16), "watch"),
        "progress": ([solid(ARROW) + ring(24, 9, 4.5, i * 360 / FRAMES, 2.6) for i in range(FRAMES)], (5, 3),
                     "left_ptr_watch half-busy"),
        "crosshair": ([lines("M16 4V13M16 19V28M4 16H13M19 16H28", 2)], (16, 16), "cross tcross"),
        "cell": ([lines("M16 6V26M6 16H26", 4, "butt")], (16, 16), "plus"),
        "move": ([solid(FOUR_WAYS)], (16, 16), "fleur all-scroll size_all"),
        "grab": ([solid(PALM)], (16, 16), "openhand"),
        "grabbing": ([solid(FIST)], (16, 16), "closedhand dnd-move dnd-none"),
        "not-allowed": ([f'<circle cx="16" cy="16" r="9.5" fill="none" stroke="{EDGE}" stroke-width="6.4"/>'
                         f'<path d="M9.5 9.5L22.5 22.5" stroke="{EDGE}" stroke-width="6.4"/>'
                         '<circle cx="16" cy="16" r="9.5" fill="none" stroke="#c0392b" stroke-width="3.6"/>'
                         '<path d="M9.5 9.5L22.5 22.5" stroke="#c0392b" stroke-width="3.6"/>'],
                        (16, 16), "crossed_circle forbidden no-drop dnd-no-drop"),
        "ew-resize": ([solid(BOTH_WAYS)], (16, 16), "e-resize w-resize sb_h_double_arrow h_double_arrow left_side right_side size_hor"),
        "ns-resize": ([turned(solid(BOTH_WAYS), 90)], (16, 16), "n-resize s-resize sb_v_double_arrow v_double_arrow top_side bottom_side size_ver"),
        "nwse-resize": ([turned(solid(BOTH_WAYS), 45)], (16, 16), "nw-resize se-resize top_left_corner bottom_right_corner bd_double_arrow size_fdiag"),
        "nesw-resize": ([turned(solid(BOTH_WAYS), -45)], (16, 16), "ne-resize sw-resize top_right_corner bottom_left_corner fd_double_arrow size_bdiag"),
        "col-resize": ([SPLIT], (16, 16), "split_h"),
        "row-resize": ([turned(SPLIT, 90)], (16, 16), "split_v"),
        "help": ([solid(ARROW) + badge("M21 21.4A2 2 0 1 1 23.4 23.2V24 M23.3 26.4V26.5", BLUE)], (5, 3), "question_arrow whats_this left_ptr_help"),
        "copy": ([solid(ARROW) + badge("M23 20V26M20 23H26", GREEN)], (5, 3), "dnd-copy"),
        "alias": ([solid(ARROW) + badge("M20.5 25.5L25 21M21.8 20.8H25.2V24.2", BLUE)], (5, 3), "link dnd-link"),
        "context-menu": ([solid(ARROW) + badge("M20.4 21H25.6M20.4 25H25.6", SLATE)], (5, 3), ""),
        "zoom-in": ([lens + lines("M13.5 10.5V16.5M10.5 13.5H16.5", 1.8)], (13, 13), ""),
        "zoom-out": ([lens + lines("M10.5 13.5H16.5", 1.8)], (13, 13), ""),
    }
    path = DATA / "cursors/RDE/cursors"
    shutil.rmtree(path.parent, ignore_errors=True)
    path.mkdir(parents=True)
    (path.parent / "index.theme").write_text("[Icon Theme]\nName=RDE\nComment=Cursors of Rusted DE\n")
    for name, (pictures, hot, others) in shapes.items():
        (path / name).write_bytes(xcursor(pictures, hot))
        for other in others.split():
            (path / other).symlink_to(name)
    print(f"{len(shapes)} cursors")


def xcursor(pictures, hot):
    """The file format of libXcursor: a table of contents, then premultiplied ARGB."""
    images = []
    for size in (24, 32, 48):
        for picture in pictures:
            raw = pixels(svg(picture, size, 32), size, size)
            data = bytearray()
            for i in range(0, len(raw), 4):
                r, g, b, a = raw[i:i + 4]
                data += bytes((b * a // 255, g * a // 255, r * a // 255, a))
            x, y = (min(size - 1, round(c * size / 32)) for c in hot)
            delay = 80 if len(pictures) > 1 else 0
            images.append((size, struct.pack("<9I", 36, 0xfffd0002, size, 1, size, size, x, y, delay) + bytes(data)))
    position = 16 + 12 * len(images)
    contents = b""
    for size, image in images:
        contents += struct.pack("<3I", 0xfffd0002, size, position)
        position += len(image)
    return b"Xcur" + struct.pack("<3I", 16, 0x10000, len(images)) + contents + b"".join(i for _, i in images)


# --- Wallpapers ---

W, H = 1920, 1200


def gradient(name, *stops, slope='x1="0" y1="0" x2="0" y2="1"'):
    marks = "".join(f'<stop offset="{at}" stop-color="{color}"/>' for at, color in stops)
    return f'<linearGradient id="{name}" {slope}>{marks}</linearGradient>'


def ridge(rng, base, height, step, rough=0.5):
    """A mountain line made by splitting the line between two points again and again."""
    points = [rng.uniform(-1, 1) for _ in range(int(W / step) + 2)]
    size = 0.5
    while len(points) < 400:
        finer = []
        for a, b in zip(points, points[1:]):
            finer += [a, (a + b) / 2 + rng.uniform(-size, size)]
        points = finer + points[-1:]
        size *= rough
    dx = W / (len(points) - 1)
    line = " ".join(f"L{i * dx:.1f} {base - p * height:.1f}" for i, p in enumerate(points))
    return f"M0 {H} {line} L{W} {H}Z"


def dune(rng, base, height, waves):
    parts = [(rng.uniform(0.6, 1) * waves * (i + 1), rng.uniform(0, 7), 1 / (i + 1.6)) for i in range(3)]
    y = lambda x: base + height * sum(k * math.sin(x / W * f + p) for f, p, k in parts)
    line = " ".join(f"L{x} {y(x):.1f}" for x in range(0, W + 1, 12))
    return f"M0 {H} {line} L{W} {H}Z"


def layers(paths, far, near):
    """Colours from `far` to `near`, one for each path."""
    mix = lambda a, b, t: "#" + "".join(
        "%02x" % int(int(a[i:i + 2], 16) * (1 - t) + int(b[i:i + 2], 16) * t) for i in (1, 3, 5))
    last = max(1, len(paths) - 1)
    return "".join(f'<path d="{p}" fill="{mix(far, near, i / last)}"/>' for i, p in enumerate(paths))


def pines(rng, base, count, tall, color):
    trees = []
    for _ in range(count):
        x, h = rng.uniform(-20, W + 20), tall * rng.uniform(0.6, 1.1)
        y = base + rng.uniform(-10, 25)
        points = [(0, -h)]
        for level in range(1, 6):
            t = level / 5
            points += [(h * 0.17 * t + 3, -h * (1 - t * 0.92)), (h * 0.09 * t, -h * (1.03 - t * 0.92))]
        side = " ".join(f"L{x + a:.0f} {y + b:.0f}" for a, b in points[1:])
        other = " ".join(f"L{x - a:.0f} {y + b:.0f}" for a, b in reversed(points[1:]))
        trees.append(f"M{x:.0f} {y - h:.0f} {side} {other}Z M{x - 3:.0f} {y - h * 0.1:.0f}h6V{y + 60:.0f}h-6Z")
    return f'<path d="{" ".join(trees)}" fill="{color}"/><rect y="{base + 10}" width="{W}" height="{H}" fill="{color}"/>'


def glow(name, color):
    return (f'<radialGradient id="{name}"><stop offset="0" stop-color="{color}" stop-opacity=".75"/>'
            f'<stop offset="1" stop-color="{color}" stop-opacity="0"/></radialGradient>')


def wallpaper(name):
    rng = random.Random(name)
    sky = f'<rect width="{W}" height="{H}" fill="url(#sky)"/>'
    if name == "Dusk":
        defs = gradient("sky", (0, "#1d3039"), (0.45, "#3d5560"), (0.68, "#b56a52"), (0.8, "#e0a070")) + glow("glow", "#f0b080")
        body = ('<circle cx="1310" cy="760" r="420" fill="url(#glow)"/><circle cx="1310" cy="760" r="88" fill="#e8794f"/>'
                + layers([ridge(rng, 800, 90, 420), ridge(rng, 880, 100, 520), ridge(rng, 970, 90, 640), ridge(rng, 1080, 70, 640)],
                         "#6d5e63", "#14232a"))
    elif name == "Dunes":
        defs = gradient("sky", (0, "#8fb8c9"), (0.5, "#d8dccb"), (0.7, "#f3e0bd")) + glow("glow", "#fff6dc")
        body = ('<circle cx="560" cy="380" r="380" fill="url(#glow)"/><circle cx="560" cy="380" r="62" fill="#fffaf0"/>'
                + layers([dune(rng, 740, 50, 5), dune(rng, 820, 60, 5), dune(rng, 930, 70, 4), dune(rng, 1060, 60, 4)],
                         "#e6c595", "#a8663c"))
    elif name == "Fjord":
        defs = (gradient("sky", (0, "#6f9fc0"), (0.55, "#cfe0e6"), (0.62, "#e8eeea"))
                + gradient("water", (0, "#b7ced6"), (1, "#33566b")))
        far = [ridge(rng, 640, 150, 480, 0.55), ridge(rng, 700, 120, 700, 0.5)]
        body = (layers(far, "#90acbb", "#5f8193")
                + f'<path d="{ridge(rng, 600, 260, 960, 0.5)}" fill="#3f6172" clip-path="url(#left)"/>'
                + f'<rect y="800" width="{W}" height="400" fill="url(#water)"/>'
                + "".join(f'<path d="M{rng.uniform(0, W):.0f} {815 + i * i * 0.42:.0f}h{rng.uniform(120, 520):.0f}" stroke="#fff" '
                          f'stroke-width="{1 + i / 12:.1f}" stroke-linecap="round" opacity=".16"/>' for i in range(30)))
        defs += '<clipPath id="left"><rect width="1920" height="800"/></clipPath>'
    elif name == "Forest":
        defs = gradient("sky", (0, "#a9c2b4"), (0.6, "#dfe8dc")) + gradient("mist", (0, "#dfe8dc00"), (1, "#c9d8cb"))
        body = ""
        for i, color in enumerate(["#a3bbac", "#7d9c8a", "#557a66", "#33574a", "#1a352d"]):
            body += pines(rng, 560 + i * 135, 70 - i * 9, 170 + i * 75, color)
            if i < 4:
                body += f'<rect y="{500 + i * 135}" width="{W}" height="230" fill="#dfe8dc" opacity=".10"/>'
    elif name == "Night":
        defs = gradient("sky", (0, "#0c1420"), (0.6, "#1d3145"), (0.85, "#34506a")) + glow("glow", "#8fb0cc")
        stars = "".join(f'<circle cx="{rng.uniform(0, W):.0f}" cy="{rng.uniform(0, 820) ** 1.0:.0f}" r="{rng.choice([0.9, 1.1, 1.4, 2.1])}" '
                        f'fill="#fff" opacity="{rng.uniform(0.25, 0.9):.2f}"/>' for _ in range(330))
        body = (stars + '<circle cx="1480" cy="300" r="260" fill="url(#glow)" opacity=".6"/><circle cx="1480" cy="300" r="58" fill="#e9eef2"/>'
                + layers([ridge(rng, 880, 110, 480), ridge(rng, 980, 90, 640), ridge(rng, 1090, 60, 640)], "#22384b", "#080e15"))
    else:  # Rust: plates of old metal
        defs = gradient("sky", (0, "#33434a"), (1, "#1f2a2f"), slope='x1="0" y1="0" x2="1" y2="1"')
        body = ""
        for color, width, start in [("#8a4a35", 300, 820), ("#b0573c", 230, 1130), ("#c8553d", 170, 1370),
                                    ("#dd8a52", 100, 1550), ("#ecc08a", 44, 1660)]:
            body += (f'<path d="M{start} -20H{start + width}L{start + width - 900} {H + 20}H{start - 900}Z" fill="#000" opacity=".18" '
                     f'transform="translate(-14 0)"/>'
                     f'<path d="M{start} -20H{start + width}L{start + width - 900} {H + 20}H{start - 900}Z" fill="{color}"/>')
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}">'
            f"<defs>{defs}</defs>{sky}{body}</svg>")


def wallpapers():
    folder = DATA / "backgrounds"
    shutil.rmtree(folder, ignore_errors=True)
    folder.mkdir()
    for name in ["Dusk", "Dunes", "Fjord", "Forest", "Night", "Rust"]:
        # A little noise hides the steps in the sky.
        jpeg = pixels(wallpaper(name), W, H, "JPEG", "-seed", "1", "-attenuate", "0.06", "+noise", "Gaussian",
                      "-sampling-factor", "4:2:0", "-quality", "86", "-strip")
        (folder / f"{name}.jpg").write_bytes(jpeg)
        print(f"{name}.jpg {len(jpeg) // 1024} KB")


# --- Boot splash ---

def plymouth():
    folder = DATA / "plymouth/rusted-de"
    folder.mkdir(parents=True, exist_ok=True)
    logo = ('<rect width="32" height="32" rx="6" fill="#c8553d"/><rect x="6" y="7" width="20" height="13" rx="2" fill="#fff"/>'
            '<rect x="6" y="22" width="20" height="3" rx="1.5" fill="#fff"/>')
    bar = lambda color, w: (f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="6"><rect width="{w}" height="6" rx="3" fill="{color}"/></svg>')
    field = ('<svg xmlns="http://www.w3.org/2000/svg" width="280" height="36"><rect x="1" y="1" width="278" height="34" rx="5" '
             'fill="#1b1d1f" stroke="#c8553d" stroke-width="2"/></svg>')
    dot = '<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><circle cx="5" cy="5" r="4" fill="#eceff1"/></svg>'
    for name, drawing, w, h in [("logo", svg(logo, 96, 32), 96, 96), ("track", bar("#223640", 200), 200, 6), ("bar", bar("#eceff1", 60), 60, 6),
                                ("field", field, 280, 36), ("dot", dot, 10, 10)]:
        (folder / f"{name}.png").write_bytes(pixels(drawing, w, h, "PNG32", "-strip"))
    print("boot splash")


PARTS = {"icons": icon_theme, "cursors": cursors, "wallpapers": wallpapers, "plymouth": plymouth}

if __name__ == "__main__":
    wanted = sys.argv[1:] or list(PARTS)
    if any(name not in PARTS for name in wanted):
        sys.exit(__doc__)
    for name in wanted:
        PARTS[name]()
