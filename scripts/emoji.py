#!/usr/bin/env python3
"""Builds BotCord's emoji table and Twemoji pack from three npm packages.

    npm pack emojibase-data discord-emoji-converter @discordapp/twemoji
    (untar each into its own folder, then)
    python3 scripts/emoji.py EMOJIBASE_DIR CONVERTER_DIR TWEMOJI_DIR

Writes crates/botcord-core/data/emoji.tsv, one emoji per line:
    emoji  category  names  search words  skin tone versions
and assets/twemoji.pack, every Twemoji SVG deflated on its own so the app
only unpacks the ones it shows.
"""
import json
import os
import struct
import sys
import zlib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
emojibase, converter, twemoji = sys.argv[1:4]

# Discord's picker categories, made from Unicode's groups. 2 is skin tone
# and hair parts, which aren't picked on their own.
CATEGORIES = {0: "people", 1: "people", 3: "nature", 4: "food", 6: "activities", 5: "travel", 7: "objects", 8: "symbols", 9: "flags"}

data = json.load(open(os.path.join(emojibase, "package/en/data.json")))
fallback_names = json.load(open(os.path.join(emojibase, "package/en/shortcodes/github.json")))
fallback_names2 = json.load(open(os.path.join(emojibase, "package/en/shortcodes/emojibase.json")))
discord = {}
for name, emoji in json.load(open(os.path.join(converter, "package/emojis.json"))).items():
    discord.setdefault(emoji, []).append(name)


def names_for(entry):
    for emoji in (entry["emoji"], entry["emoji"].replace("️", "")):
        if emoji in discord:
            return discord[emoji]
    for table in (fallback_names, fallback_names2):
        found = table.get(entry["hexcode"])
        if found:
            return [found] if isinstance(found, str) else found
    return [entry["label"].replace(" ", "_").replace(":", "").lower()]


def skin_versions(entry):
    skins = entry.get("skins") or []
    by_tone = {}
    for skin in skins:
        tone = skin["tone"]
        tones = tone if isinstance(tone, list) else [tone]
        if len(set(tones)) == 1:
            by_tone.setdefault(tones[0], skin["emoji"])
    return [by_tone[tone] for tone in range(1, 6)] if len(by_tone) == 5 else []


lines = []
for entry in sorted(data, key=lambda entry: entry.get("order", 1 << 30)):
    category = CATEGORIES.get(entry.get("group"))
    if category is None:
        continue
    names = names_for(entry)
    words = sorted(set(entry.get("tags", []) + entry["label"].replace(":", "").lower().split()))
    row = [entry["emoji"], category, " ".join(names), " ".join(words), " ".join(skin_versions(entry))]
    assert all("\t" not in field and "\n" not in field for field in row)
    lines.append("\t".join(row))

with open(os.path.join(ROOT, "crates/botcord-core/data/emoji.tsv"), "w") as out:
    out.write("\n".join(lines) + "\n")

svgs = sorted(os.listdir(os.path.join(twemoji, "package/dist/svg")))
index = bytearray(struct.pack("<I", len(svgs)))
blob = bytearray()
for file in svgs:
    name = file.removesuffix(".svg").encode()
    raw = open(os.path.join(twemoji, "package/dist/svg", file), "rb").read()
    packer = zlib.compressobj(9, zlib.DEFLATED, -15)
    packed = packer.compress(raw) + packer.flush()
    index += struct.pack("<B", len(name)) + name + struct.pack("<II", len(blob), len(packed))
    blob += packed

with open(os.path.join(ROOT, "assets/twemoji.pack"), "wb") as out:
    out.write(index + blob)
print(f"{len(lines)} emoji, {len(svgs)} pictures, pack {len(index) + len(blob)} bytes")
