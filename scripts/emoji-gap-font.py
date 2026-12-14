#!/usr/bin/env python3
"""Builds assets/fonts/BotCordEmojiGap.ttf: one empty glyph, at U+E000,
as wide as an emoji in Discord (1.375em plus its margins). Text puts it where
an emoji goes, then the emoji's picture is drawn over the gap.

    pip install fonttools && python3 scripts/emoji-gap-font.py
"""
import os

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
EM = 1000
WIDTH = 1525

builder = FontBuilder(EM, isTTF=True)
# GPUI only takes a font with an "m" in it, which it measures with.
builder.setupGlyphOrder([".notdef", "gap", "m"])
builder.setupCharacterMap({0xE000: "gap", ord("m"): "m"})
empty = TTGlyphPen(None).glyph()
builder.setupGlyf({".notdef": empty, "gap": empty, "m": empty})
builder.setupHorizontalMetrics({".notdef": (0, 0), "gap": (WIDTH, 0), "m": (WIDTH, 0)})
builder.setupHorizontalHeader(ascent=969, descent=-242)
builder.setupNameTable({"familyName": "BotCord Emoji Gap", "styleName": "Regular", "psName": "BotCordEmojiGap-Regular"})
builder.setupOS2(sTypoAscender=969, sTypoDescender=-242, usWinAscent=969, usWinDescent=242)
builder.setupPost()
builder.save(os.path.join(ROOT, "assets/fonts/BotCordEmojiGap.ttf"))
