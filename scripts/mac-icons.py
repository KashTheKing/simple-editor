#!/usr/bin/env python3
"""Build assets/fonts/SimpleEditorIcons.ttf, the icon font of the macOS build.

    python3 -m venv <venv> && <venv>/bin/pip install fonttools pillow
    <venv>/bin/python scripts/mac-icons.py [--src DIR] [--out FILE] [--sheet sheet.png]

The UI draws its icons as text, at the codepoints of Windows' icon fonts (Segoe Fluent Icons / Segoe
MDL2 Assets). macOS has neither, and they may not be shipped. This font puts icons of Microsoft's
Fluent UI System Icons (MIT) at the SAME codepoints, so no caller changes: `Glyph::icon`
(src/ui/tools.rs), `icon` (src/player/chrome.rs), src/ui/titlebar.rs, src/ui/media_bar.rs.

- ICONS: every codepoint the app draws in the icon family. Full-em squares (advance = em, ascent = em,
  descent = 0), centred, which is what the Segoe fonts have, so the layout is the same on both systems.
- CUSTOM: the few Fluent has no icon for, drawn here.
- EMOJI: macOS has emoji only as colour bitmaps, which egui cannot draw. Those Fluent has a picture for
  are here in one colour, sitting on the text line. The font is a fallback of the UI text font too.

The upstream files are pinned by commit and checksum; without --src they are downloaded into a new
temporary folder. The output is deterministic. Add an icon: a row here, run, look at the sheet.
"""
import argparse
import hashlib
import json
import math
import os
import sys
import tempfile
import urllib.request

from fontTools.fontBuilder import FontBuilder
from fontTools.misc.transform import Transform
from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont

COMMIT = "22975127fa97406fba794a2e383b2eabd24a82f9"
URL = f"https://raw.githubusercontent.com/microsoft/fluentui-system-icons/{COMMIT}/fonts/"
FILES = {
    "FluentSystemIcons-Regular.ttf": "dcbc53cef37733e7b872c9909aec4d09dab7583879ccebc6c8574236280f1efb",
    "FluentSystemIcons-Regular.json": "0b2a831d13a0601e68298ee806971299e18837bb78815170f3464ed476be6ec6",
    "FluentSystemIcons-Filled.ttf": "4bca8bf545d00b7a12c226748d78fd483a77fa314c45dbaed1fedd56cb275eaf",
    "FluentSystemIcons-Filled.json": "8dd85fdb51650da93404583c12e0823cae4633bb252b8b2c7d6ea839840af101",
}

EM = 2048
FAMILY = "Simple Editor Icons"
# Fluent draws inside a margin (ink ~14 of 16), Segoe fills the em (ink ~15-16): grown to match.
GROW = 1.12
MARGIN = 0.02  # of the em, kept free on every side
STROKE = GROW / 16  # the line weight of the 16 px icons after GROW

# codepoint: Fluent name ("!" = the filled style)
ICONS = {
    0xE11C: "arrow_upload",  # Glyph::PlaceOnTop, an arrow up to a bar
    0xE140: "arrow_enter",  # Glyph::Append, an arrow into a box
    0xE1D9: "arrow_expand",  # Glyph::Maximize, outward arrows
    0xE290: "text_indent_decrease_ltr",
    0xE291: "text_indent_increase_ltr",
    0xE627: "rewind",
    0xE628: "fast_forward",
    0xE70B: "notepad",  # QuickNote
    0xE70F: "edit",
    0xE711: "dismiss",
    0xE712: "more_horizontal",
    0xE713: "settings",
    0xE714: "video",
    0xE718: "pin",
    0xE71B: "link",
    0xE71E: "search",  # Zoom, a plain magnifier: search boxes use it too
    0xE720: "mic",
    0xE721: "search",
    0xE722: "camera",
    0xE728: "star_line_horizontal_3",  # FavoriteList
    0xE72A: "arrow_right",
    0xE72E: "lock_closed",
    0xE734: "star",
    0xE739: "square",
    0xE73E: "checkmark",
    0xE73F: "arrow_minimize",  # BackToWindow
    0xE740: "arrow_maximize",  # FullScreen
    0xE74E: "save",
    0xE74F: "speaker_mute",
    0xE756: "window_console",
    0xE765: "keyboard",
    0xE767: "speaker_2",
    0xE768: "play",
    0xE769: "pause",
    0xE76B: "chevron_left",
    0xE76C: "chevron_right",
    0xE77F: "clipboard_paste",
    0xE78B: "share_ios",  # an arrow up out of a box
    0xE790: "color",
    0xE7A6: "arrow_redo",
    0xE7A7: "arrow_undo",
    0xE7A8: "crop",
    0xE7AD: "arrow_rotate_clockwise",
    0xE7B8: "box",
    0xE7BA: "warning",
    0xE7C1: "flag",
    0xE7C3: "document",
    0xE7F0: "closed_caption",
    0xE7F4: "desktop",
    0xE7F6: "headphones",
    0xE80F: "home",
    0xE81C: "history",
    0xE81E: "layer",
    0xE823: "clock",
    0xE838: "folder_open",
    0xE890: "eye",
    0xE892: "previous",
    0xE893: "next",
    0xE895: "arrow_sync",
    0xE8A7: "open",
    0xE8A9: "grid",
    0xE8AB: "arrow_swap",
    0xE8B0: "cursor",
    0xE8B1: "arrow_shuffle",
    0xE8B2: "filmstrip",
    0xE8B5: "arrow_download",  # Import
    0xE8B7: "folder",
    0xE8BD: "comment_text",
    0xE8C6: "cut",
    0xE8C8: "copy",
    0xE8D2: "text_font",
    0xE8D6: "music_note_2",
    0xE8E4: "text_align_left",
    0xE8EA: "phone",
    0xE8EC: "tag",
    0xE8ED: "arrow_repeat_1",
    0xE8EE: "arrow_repeat_all",
    0xE8FD: "text_bullet_list",
    0xE908: "data_bar_vertical_ascending!",
    0xE90F: "wrench",
    0xE916: "timer",
    0xE91F: "circle!",
    0xE92C: "picture_in_picture_enter",
    0xE92D: "picture_in_picture_exit",
    0xE945: "flash",
    0xE946: "info",
    0xE978: "stop!",
    0xE992: "speaker_0",
    0xE993: "speaker_1",
    0xE994: "speaker_2",
    0xE9A6: "full_screen_maximize",  # corner brackets
    0xE9D2: "data_area",
    0xE9D9: "pulse_square",
    0xEA38: "weather_snowflake",
    0xEA3A: "circle",
    0xEAFC: "data_trending",
    0xEC4F: "music_note_2",
    0xECCC: "circle_small!",
    0xED1A: "eye_off",
    0xED3C: "skip_back_10",
    0xED3D: "skip_forward_30",
    0xEDD9: "caret_left!",
    0xEDDA: "caret_right!",
    0xEDDB: "caret_up!",
    0xEDDC: "caret_down!",
    0xEDE1: "arrow_export_up",  # Export
    0xEE93: "rectangle_landscape_clock",
    0xEF3C: "eyedropper",
    0xF0E2: "table",  # GridView
    0xF16A: "circle_hint",
    0xF22C: "connected",
    0xF272: "target",
    0xF354: "color!",
    0xF59E: "rectangle_portrait",
    0xF5A1: "rectangle_landscape",
    0xF5B0: "play!",
    0xF61F: "device_eq",
    0xF7AF: "line",
    0xF8AC: "previous!",
    0xF8AD: "next!",
    0xF8AE: "pause!",
    0x10FFFC: "skip_forward_10",  # player FORWARD10: the Segoe fonts have none, the player builds it there
}

# These keep their upstream size: grown they would touch the em's edge or outweigh their neighbours.
NO_GROW = {"circle_small!", "circle!", "stop!", "chevron_left", "chevron_right"}

# text symbols and emoji: "characters": Fluent name
EMOJI = {
    "⏭": "next!", "⏮": "previous!", "⏸": "pause!", "⏯": "video_play_pause", "⏹": "stop!", "⏺": "circle!",
    "⏵": "caret_right!", "⏴": "caret_left!",  # egui's own submenu and tab-bar arrows: small
    "⋯": "more_horizontal", "⋮": "more_vertical", "⏩": "fast_forward!", "⏪": "rewind!", "⏏": "arrow_eject!", "ⓘℹ": "info", "🗁📂": "folder_open",
    "📁🗀🗂": "folder", "🎞📽": "filmstrip", "👁👀": "eye", "🎬": "movies_and_tv", "🎥📹": "video", "📷📸": "camera",
    "📺": "tv", "🎵🎶": "music_note_2", "🎤🎙": "mic", "🎧": "headphones", "🎸": "guitar", "💿📀💽": "cd",
    "🔊": "speaker_2", "🔉": "speaker_1", "🔈": "speaker_0", "🔇": "speaker_mute", "📢📣": "megaphone",
    "🔔": "alert", "🔕": "alert_off", "🎮🕹": "games", "🎯": "target", "🧩": "puzzle_piece", "🎨": "color",
    "🖌": "paint_brush", "✏📝🖊🖋": "edit", "✂": "cut", "📌📍": "pin", "📎🖇": "attach", "🔗": "link",
    "🔍🔎": "search", "🔒🔐": "lock_closed", "🔓": "lock_open", "🔑🗝": "key", "⚙": "settings", "🔧🛠🔨": "wrench",
    "🗑": "delete", "💾": "save", "📅📆🗓": "calendar", "📋": "clipboard", "📄📃": "document", "📚📖📕📗📘📙": "book",
    "🔖": "bookmark", "🏷": "tag", "📊": "data_bar_vertical", "📈": "arrow_trending", "📉": "arrow_trending_down",
    "✉📧📨📩💌": "mail", "📱": "phone", "📞☎": "call", "💻": "laptop", "🖥": "desktop", "⌨": "keyboard",
    "🖨": "print", "🔋": "battery_10", "🔌": "plug_connected", "💡": "lightbulb", "🔦": "flashlight",
    "💬🗨": "chat", "🗯": "comment", "💭": "thinking", "⏰": "clock_alarm", "🕐🕑🕒🕓🕔🕕🕖🕗🕘🕙🕚🕛": "clock",
    "⏱⏲": "timer", "⌛⏳": "hourglass_half", "🏆": "trophy", "🥇🏅🎖": "medal", "🥈🥉": "ribbon", "👑": "crown",
    "💎": "diamond", "🎁": "gift", "🎈": "balloon", "🎉🎊": "sparkle!", "✨": "sparkle", "⭐🌟": "star!",
    "🔥": "fire", "💥": "flash!", "💯": "document_100", "🚀": "rocket", "✈": "airplane", "🚗🚙": "vehicle_car",
    "🚌": "vehicle_bus", "🚲": "vehicle_bicycle", "🚢": "vehicle_ship", "🚚": "vehicle_truck", "🚇🚆": "vehicle_subway",
    "🏠🏡": "home", "🏢🏬🏭": "building", "🏖🏝": "beach", "⛰🏔": "mountain_location_top", "🌍🌎🌏": "earth",
    "🌐": "globe", "☀🌞": "weather_sunny", "🌙🌛🌜": "weather_moon", "☁": "weather_cloudy", "⛅🌤": "weather_partly_cloudy_day",
    "🌧": "weather_rain", "🌨": "weather_snow", "⛈🌩": "weather_thunderstorm", "❄": "weather_snowflake",
    "🌊": "water", "💧💦": "drop", "☔☂🌂": "umbrella", "🍀🌿🍃": "leaf_three", "🌲🎄": "tree_evergreen", "🌳": "tree_deciduous",
    "🐱🐈": "animal_cat", "🐶🐕": "animal_dog", "🐰🐇": "animal_rabbit", "🐢": "animal_turtle", "🐾": "animal_paw_print",
    "🐛🐞": "bug", "🍕": "food_pizza", "🎂🍰": "food_cake", "🍎🍏": "food_apple", "🍔": "food", "🍺🍻": "drink_beer",
    "🍷🥂": "drink_wine", "☕": "drink_coffee", "🍸🍹": "drink_margarita", "⚽": "sport_soccer", "🏀": "sport_basketball",
    "⚾": "sport_baseball", "🏈": "sport_american_football", "🏋💪": "dumbbell", "💊": "pill", "💉": "syringe", "🔬": "microscope", "🧪": "beaker",
    "🎓": "hat_graduation", "👓🕶": "glasses", "👕": "shirt", "💼": "briefcase", "🎒": "backpack", "🛒": "cart",
    "💰💵💸": "money", "💳": "payment", "🏦": "building_bank", "🛡": "shield", "🤖": "bot", "🧠": "brain",
    "❤🧡💛💚💙💜🖤🤍💖💗💓": "heart!", "💔": "heart_broken", "👍": "thumb_like", "👎": "thumb_dislike", "👋": "hand_wave",
    "✋🖐": "hand_right", "👉☝👆": "hand_point", "🙌👏": "hand_multiple", "🙏": "hand_open_heart", "🤝": "handshake",
    "👤": "person", "👥👪": "people", "🏃": "person_running", "🚶": "person_walking", "💤😴": "snooze",
    "✅☑": "checkmark_square", "❌": "dismiss!", "❎": "dismiss_square", "🚫⛔": "prohibited", "❓❔": "question!", "❗❕": "important!",
    "➕": "add!", "➖": "subtract!", "♻": "arrow_sync", "🔄": "arrow_sync", "🔁": "arrow_repeat_all", "🔂": "arrow_repeat_1",
    "🔀": "arrow_shuffle", "⬆": "arrow_up!", "⬇": "arrow_down!", "⬅": "arrow_left!", "➡": "arrow_right!", "🟥🟧🟨🟩🟦🟪⬛": "square!",
    "⬜": "square", "🔴🟠🟡🟢🔵🟣⚫": "circle!", "⚪": "circle", "🔶🔷🔸🔹": "diamond!",
    # faces: the nearest of the few Fluent has
    "😀😃😊☺😇🙂🤗🥰😍😘😋🥲": "emoji", "😄😁😆😅🤣😂🤪😝😛😜": "emoji_laugh", "😉🙃😏": "emoji_smile_slight",
    "😎": "emoji_meme", "🥳🤩": "emoji_sparkle", "😢😭😞😔🙁☹😩😫🥺😿": "emoji_sad", "😕😟😒🙄": "emoji_sad_slight",
    "😠😡🤬👿😤": "emoji_angry", "😮😱😯😲🤯😳😨": "emoji_surprise", "😐😑😶🤔🤨": "emoji_meh", "🤭🤫🤦": "emoji_hand",
    "🎭": "emoji_multiple",
}  # fmt: skip

# joiners and modifiers that would show as a box after the emoji they belong to: nothing, no width
EMPTY = [0xFE0E, 0xFE0F, 0x200D, 0x20E3, *range(0x1F3FB, 0x1F400)]


# ---------------------------------------------------------------- drawing: contours are lists of (x, y, on)
# in em fractions, y up, centre (0.5, 0.5); outer contours clockwise, holes anticlockwise (TrueType)
def rrect(x0, y0, x1, y1, r=0.0, hole=False):
    r = min(r, (x1 - x0) / 2, (y1 - y0) / 2)
    if r <= 0:
        c = [(x0, y0, 1), (x0, y1, 1), (x1, y1, 1), (x1, y0, 1)]
    else:
        c = []
        for cx, cy, a in ((x0 + r, y0 + r, 270), (x0 + r, y1 - r, 180), (x1 - r, y1 - r, 90), (x1 - r, y0 + r, 0)):
            c += arc(cx, cy, r, a, a - 90)
    return c[::-1] if hole else c


def arc(cx, cy, r, a0, a1):
    """Quadratic arc from a0 to a1 degrees, in steps of at most 45."""
    n = max(1, math.ceil(abs(a1 - a0) / 45))
    st = math.radians((a1 - a0) / n)
    out = []
    for i in range(n):
        a = math.radians(a0) + i * st
        k = r / math.cos(st / 2)
        out += [(cx + r * math.cos(a), cy + r * math.sin(a), 1), (cx + k * math.cos(a + st / 2), cy + k * math.sin(a + st / 2), 0)]
    a = math.radians(a1)
    return out + [(cx + r * math.cos(a), cy + r * math.sin(a), 1)]


def disc(cx, cy, r, hole=False):
    c = arc(cx, cy, r, 360, 0)[:-1]
    return c[::-1] if hole else c


def ring(cx, cy, r, w):
    return [disc(cx, cy, r), disc(cx, cy, r - w, True)]


def frame(x0, y0, x1, y1, r, w):
    return [rrect(x0, y0, x1, y1, r), rrect(x0 + w, y0 + w, x1 - w, y1 - w, max(r - w, 0), True)]


def poly(*pts):
    a = sum(p[0] * q[1] - q[0] * p[1] for p, q in zip(pts, pts[1:] + pts[:1]))
    return [(x, y, 1) for x, y in (pts if a < 0 else pts[::-1])]


def stroke(x0, y0, x1, y1, w, cap="round"):
    a = math.degrees(math.atan2(y1 - y0, x1 - x0))
    h = w / 2
    if cap == "round":
        return arc(x0, y0, h, a + 270, a + 90) + arc(x1, y1, h, a + 90, a - 90)
    dx, dy = -math.sin(math.radians(a)) * h, math.cos(math.radians(a)) * h
    return poly((x0 + dx, y0 + dy), (x1 + dx, y1 + dy), (x1 - dx, y1 - dy), (x0 - dx, y0 - dy))


def wave(cx, cy, r, half, w):
    """A sound wave: a stroked arc round (cx, cy), open to the left."""
    o, i = arc(cx, cy, r + w / 2, half, -half), arc(cx, cy, r - w / 2, -half, half)
    e = lambda a: arc(cx + r * math.cos(math.radians(a)), cy + r * math.sin(math.radians(a)), w / 2, a if a > 0 else a, (a + 180) if a > 0 else (a - 180))
    return [o + i, e(half), e(-half)]


def custom(F):
    """Codepoint: contours. `F(name, scale, cx, cy)` places a Fluent icon."""
    w = STROKE
    c = {}
    # window buttons: Segoe's Chrome* glyphs, drawn at 10 px, one pixel wide and edge to edge
    h = 0.1
    c[0xE921] = [rrect(0, 0.45, 1, 0.55)]
    c[0xE922] = frame(0, 0, 1, 1, 0.1, h)
    c[0xE923] = [*frame(0, 0, 0.8, 0.8, 0.1, h), rrect(0.2, 0.9, 1, 1), rrect(0.9, 0.2, 1, 0.95)]
    k = h / 2
    c[0xE8BB] = [stroke(k, k, 1 - k, 1 - k, h, "butt"), stroke(k, 1 - k, 1 - k, k, h, "butt")]
    # Compare: a square, its left half filled
    c[0xE746] = [*frame(0.08, 0.08, 0.92, 0.92, 0.16, w), poly((0.12, 0.12), (0.12, 0.88), (0.5, 0.88), (0.5, 0.12))]
    # Tape: a cassette - the shell, two reels, the tape window's trapezium below
    c[0xE77C] = [
        *frame(0.02, 0.15, 0.98, 0.85, 0.12, w), *ring(0.32, 0.56, 0.12, w * 0.9), *ring(0.68, 0.56, 0.12, w * 0.9),
        stroke(0.27, 0.185, 0.33, 0.315, w), stroke(0.33, 0.315, 0.67, 0.315, w), stroke(0.67, 0.315, 0.73, 0.185, w),
    ]
    # PlayRect (Slideshow): a play triangle in a wide frame
    c[0xE786] = [*frame(0.02, 0.15, 0.98, 0.85, 0.14, w), *F("play!", 0.56, 0.52, 0.5)]
    # Lut (Light): a sun, half of it filled: brightness and contrast
    half = arc(0.5, 0.5, 0.2, 270, 90)
    c[0xE793] = [*ring(0.5, 0.5, 0.21, w), half, *(
        stroke(0.5 + 0.34 * math.cos(a), 0.5 + 0.34 * math.sin(a), 0.5 + 0.45 * math.cos(a), 0.5 + 0.45 * math.sin(a), w)
        for a in (i * math.pi / 4 for i in range(8))
    )]
    # Transition: two overlapping squares
    c[0xEF1F] = [*frame(0.04, 0.3, 0.7, 0.96, 0.13, w), *frame(0.3, 0.04, 0.96, 0.7, 0.13, w)]
    # Sequence: a lane carrying two blocks
    c[0xF57B] = [
        stroke(0.06, 0.86, 0.94, 0.86, w), stroke(0.06, 0.14, 0.94, 0.14, w),
        *frame(0.03, 0.29, 0.46, 0.71, 0.1, w), *frame(0.54, 0.29, 0.97, 0.71, 0.1, w),
    ]
    # Sliders (Equalizer): three upright faders
    c[0xE9E9] = []
    for x, y in ((0.18, 0.34), (0.5, 0.66), (0.82, 0.42)):
        c[0xE9E9] += [*ring(x, y, 0.12, w), stroke(x, y + 0.12, x, 0.94, w), stroke(x, 0.06, x, y - 0.12, w)]
    # Volume at its loudest: speaker_2 is two waves (volume 2); a third, wider one
    c[0xE995] = [*F("speaker_2", GROW, 0.42, 0.5), *wave(0.38, 0.5, 0.56, 38, w)]
    return c


# ---------------------------------------------------------------- the upstream fonts
class Fluent:
    def __init__(self, src):
        self.font, self.map, self.gs = {}, {}, {}
        for st, name in (("regular", "Regular"), ("filled", "Filled")):
            f = TTFont(os.path.join(src, f"FluentSystemIcons-{name}.ttf"))
            self.font[st], self.gs[st] = f, f.getGlyphSet()
            with open(os.path.join(src, f"FluentSystemIcons-{name}.json"), encoding="utf-8") as h:
                self.map[st] = json.load(h)

    def contours(self, name):
        """The icon as contours in em fractions, and the grid size it was drawn on. The 16 px drawing when
        there is one (its lines are made for this size), else 20 or 24."""
        st = "filled" if name.endswith("!") else "regular"
        n = name.rstrip("!")
        for z in (16, 20, 24, 28, 12, 32, 48):
            cp = self.map[st].get(f"ic_fluent_{n}_{z}_{st}")
            if cp:
                break
        else:
            sys.exit(f"Fluent has no icon {name!r}")
        g = self.font[st].getBestCmap()[cp]
        pen = DecomposingRecordingPen(self.gs[st])
        self.gs[st][g].draw(pen)
        upm = self.font[st]["head"].unitsPerEm
        out, cur = [], None
        for op, a in pen.value:
            p = [(x / upm, y / upm) if q else None for q in a for x, y in [q or (0, 0)]]
            if op == "moveTo":
                cur = [(*p[0], 1)]
            elif op == "lineTo":
                cur.append((*p[0], 1))
            elif op == "qCurveTo":
                assert p[-1] is not None
                for i, q in enumerate(p[:-1]):  # implied on-curve points made explicit
                    cur.append((*q, 0))
                    if i < len(p) - 2:
                        cur.append(((q[0] + p[i + 1][0]) / 2, (q[1] + p[i + 1][1]) / 2, 1))
                cur.append((*p[-1], 1))
            elif op == "closePath":
                if len(cur) > 1 and cur[0][:2] == cur[-1][:2] and cur[-1][2]:
                    cur.pop()
                out.append(cur)
            else:
                sys.exit(f"{name}: unexpected {op}")
        return [orient(c, sum(inside(c[0], o) for o in out if o is not c) % 2) for c in out], z


def inside(p, c):
    """Is point `p` inside contour `c` (even-odd, on its points)?"""
    hit = False
    for a, b in zip(c, c[1:] + c[:1]):
        if (a[1] > p[1]) != (b[1] > p[1]) and p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]:
            hit = not hit
    return hit


def orient(c, hole):
    """Clockwise, or anticlockwise for a hole: upstream drawings run either way, some both, and `embolden`
    would thin what runs the wrong way."""
    area = sum(p[0] * q[1] - q[0] * p[1] for p, q in zip(c, c[1:] + c[:1]))
    return c if (area > 0) == bool(hole) else c[::-1]


def bounds(cs):
    xs = [p[0] for c in cs for p in c]
    ys = [p[1] for c in cs for p in c]
    return min(xs), min(ys), max(xs), max(ys)


def place(cs, k, cx=0.5, cy=0.5, ox=0.5, oy=0.5):
    """Scale by `k` about (ox, oy), which lands on (cx, cy)."""
    return [[((x - ox) * k + cx, (y - oy) * k + cy, on) for x, y, on in c] for c in cs]


def embolden(cs, d):
    """Move every contour outwards by `d` / 2 (FreeType's FT_Outline_Embolden): the icons drawn on a 20 or
    24 px grid have thinner lines than the 16 px ones beside them."""
    out = []
    for c in cs:
        n, new = len(c), []
        for i, (x, y, on) in enumerate(c):
            j, k = i - 1, (i + 1) % n
            while j > i - n and math.dist(c[j][:2], (x, y)) < 1e-6:
                j -= 1
            while k != i and math.dist(c[k][:2], (x, y)) < 1e-6:
                k = (k + 1) % n
            (ax, ay), (bx, by) = (x - c[j][0], y - c[j][1]), (c[k][0] - x, c[k][1] - y)
            la, lb = math.hypot(ax, ay) or 1, math.hypot(bx, by) or 1
            ax, ay, bx, by = ax / la, ay / la, bx / lb, by / lb
            q = 1 + ax * bx + ay * by  # both edges' left normals, meeting at the mitre
            nx, ny = (-(ay + by), ax + bx)
            q = max(q, 0.3)
            new.append((x + nx / q * d / 2, y + ny / q * d / 2, on))
        out.append(new)
    return out


def fluent_icon(F, name, grow=GROW):
    cs, z = F.contours(name)
    heavy = 0.0
    if z > 16:
        grow *= 1.06  # those grids leave a wider margin
        if not name.endswith("!"):
            heavy = STROKE - grow / z
    # whole icons stay where their grid puts them, but no ink leaves the em
    x0, y0, x1, y1 = bounds(cs)
    reach = max(0.5 - x0, x1 - 0.5, 0.5 - y0, y1 - 0.5) + heavy / 2
    k = min(grow, (0.5 - MARGIN) / reach)
    cs = place(cs, k)
    return embolden(cs, heavy) if heavy > 0.002 else cs


# ---------------------------------------------------------------- the font
def glyph(cs, dy=0.0):
    pen = TTGlyphPen(None)
    t = TransformPen(pen, Transform(EM, 0, 0, EM, 0, dy * EM))
    for c in cs:
        s = next(i for i, p in enumerate(c) if p[2])
        c = c[s:] + c[:s]
        t.moveTo(c[0][:2])
        q = []
        for x, y, on in c[1:]:
            if on:
                t.qCurveTo(*q, (x, y)) if q else t.lineTo((x, y))
                q = []
            else:
                q.append((x, y))
        if q:
            t.qCurveTo(*q, c[0][:2])
        t.closePath()
    g = pen.glyph(dropImpliedOnCurves=True)
    g.coordinates.toInt()
    return g


def build(src, out):
    F = Fluent(src)

    def at(name, k, cx, cy):
        cs, _ = F.contours(name)
        x0, y0, x1, y1 = bounds(cs)
        return place(cs, k, cx, cy, (x0 + x1) / 2 if name == "play!" else 0.5, (y0 + y1) / 2)

    glyphs = {".notdef": glyph(frame(0.1, 0.05, 0.9, 0.95, 0, 0.06)), "empty": TTGlyphPen(None).glyph()}
    adv = {".notdef": EM, "empty": 0}
    cmap = {cp: "empty" for cp in EMPTY}
    label = {}
    for cp, name in ICONS.items():
        glyphs[f"u{cp:04X}"] = glyph(fluent_icon(F, name, 1.0 if name in NO_GROW else GROW))
        label[cp] = name
    for cp, cs in custom(at).items():
        assert cp not in ICONS, hex(cp)
        glyphs[f"u{cp:04X}"] = glyph(cs)
        label[cp] = "(drawn)"
    for cp in label:
        cmap[cp] = f"u{cp:04X}"
        adv[f"u{cp:04X}"] = EM
    # emoji sit on the text line: centred on the capitals (0.36 em up), with a little air either side. The
    # UI puts every fallback font's baseline on the text's (`mac::fonts`), which this relies on
    for chars, name in EMOJI.items():
        g = "e_" + name.replace("!", "_filled")
        if g not in glyphs:
            cs = place(fluent_icon(F, name, 1.0), 1.0, 0.54, 0.5)
            glyphs[g], adv[g] = glyph(cs, -0.14), round(EM * 1.08)
        for ch in chars:
            cp = ord(ch)
            assert cp not in cmap, f"{ch} twice"
            cmap[cp] = g
    order = [".notdef", *sorted(g for g in glyphs if g != ".notdef")]
    fb = FontBuilder(EM, isTTF=True)
    fb.setupGlyphOrder(order)
    fb.setupCharacterMap(cmap)
    fb.setupGlyf({g: glyphs[g] for g in order})
    glyf = fb.font["glyf"]
    fb.setupHorizontalMetrics({g: (adv[g], getattr(glyf[g], "xMin", 0)) for g in order})
    fb.setupHorizontalHeader(ascent=EM, descent=0, lineGap=0)
    fb.setupNameTable({
        "copyright": "Icons from Fluent UI System Icons, Copyright (c) 2020 Microsoft Corporation (MIT License)",
        "familyName": FAMILY, "styleName": "Regular", "uniqueFontIdentifier": FAMILY, "fullName": FAMILY,
        "psName": FAMILY.replace(" ", ""), "version": "Version 1.0",
        "licenseDescription": "MIT License", "licenseInfoURL": "https://github.com/microsoft/fluentui-system-icons/blob/main/LICENSE",
    })  # fmt: skip
    fb.setupOS2(sTypoAscender=EM, sTypoDescender=0, sTypoLineGap=0, usWinAscent=EM, usWinDescent=0)
    fb.setupPost(keepGlyphNames=False)
    fb.setupMaxp()
    # deterministic: a fixed date
    fb.font["head"].created = fb.font["head"].modified = 0
    fb.font.recalcTimestamp = False
    fb.save(out)
    print(f"{out}: {len(label)} icons, {len(cmap) - len(label) - len(EMPTY)} emoji, {os.path.getsize(out)} bytes")
    return label


def sheet(font, label, out):
    from PIL import Image, ImageDraw, ImageFont

    big, small = (ImageFont.truetype(font, z) for z in (48, 14))
    try:
        text = ImageFont.truetype("/System/Library/Fonts/Supplemental/Arial.ttf", 11)
    except OSError:
        text = ImageFont.load_default()
    cells = [(cp, f"{cp:04X} {n}") for cp, n in sorted(label.items())] + [(ord(k[0]), n) for k, n in EMOJI.items()]
    cols, w, h = 11, 130, 78
    im = Image.new("RGB", (cols * w, math.ceil(len(cells) / cols) * h), "white")
    d = ImageDraw.Draw(im)
    for i, (cp, n) in enumerate(cells):
        x, y = i % cols * w, i // cols * h
        d.rectangle((x + 11, y + 5, x + 59, y + 53), outline="#cfe0ff")
        # drawn from the baseline: the em box is 48 px up from it
        d.text((x + 11, y + 53), chr(cp), font=big, fill="black", anchor="ls")
        d.text((x + 80, y + 40), chr(cp), font=small, fill="black", anchor="ls")
        d.text((x + 3, y + 60), n[:22], font=text, fill="#555")
    im.save(out)


def main():
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--src", help="folder with the four upstream files (else they are downloaded)")
    ap.add_argument("--out", default=os.path.join(root, "assets", "fonts", "SimpleEditorIcons.ttf"))
    ap.add_argument("--sheet", help="also write a contact sheet of every glyph here (needs Pillow)")
    a = ap.parse_args()
    src = a.src
    if not src:
        src = tempfile.mkdtemp(prefix="fluent-icons-")
        for f in FILES:
            urllib.request.urlretrieve(URL + f, os.path.join(src, f))
    for f, sha in FILES.items():
        with open(os.path.join(src, f), "rb") as h:
            if hashlib.sha256(h.read()).hexdigest() != sha:
                sys.exit(f"{f}: not the pinned file (sha256 differs)")
    label = build(src, a.out)
    if a.sheet:
        sheet(a.out, label, a.sheet)


if __name__ == "__main__":
    main()
