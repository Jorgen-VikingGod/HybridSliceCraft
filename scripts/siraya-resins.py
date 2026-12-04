#!/usr/bin/env python3
"""Turns Siraya Tech's tested resin settings into assets/resins/siraya-tech.tsv.

The settings come from the Open Resin Alliance's Siraya Tech plugin for DragonFruit
(https://github.com/Open-Resin-Alliance/df-plugin-sirayatech, MIT License), which holds
Siraya Tech's published exposure times for 50 printers. Run it once after the plugin changes:

    git clone https://github.com/Open-Resin-Alliance/df-plugin-sirayatech /tmp/siraya
    python3 scripts/siraya-resins.py /tmp/siraya > assets/resins/siraya-tech.tsv

Only printers HybridSliceCraft has built in are kept. The names are tidied (one spelling per
resin), and the remarks Siraya Tech put in some names become a note.
"""

import json
import re
import sys
from pathlib import Path

# The plugin's file for each printer, and the name of our built-in printer.
PRINTERS = {
    "anycubic/photon-d2": "Anycubic Photon D2",
    "anycubic/photon-m3": "Anycubic Photon M3",
    "anycubic/photon-m3-max": "Anycubic Photon M3 Max",
    "anycubic/photon-m3-premium": "Anycubic Photon M3 Premium",
    "anycubic/photon-mono": "Anycubic Photon Mono",
    "anycubic/photon-mono-2": "Anycubic Photon Mono 2",
    "anycubic/photon-mono-4": "Anycubic Photon Mono 4",
    "anycubic/photon-mono-4-ultra": "Anycubic Photon Mono 4 Ultra",
    "anycubic/photon-mono-4k": "Anycubic Photon Mono 4K",
    "anycubic/photon-mono-m5": "Anycubic Photon Mono M5",
    "anycubic/photon-mono-m5s": "Anycubic Photon Mono M5s",
    "anycubic/photon-mono-m5s-pro": "Anycubic Photon Mono M5s Pro",
    "anycubic/photon-mono-m7": "Anycubic Photon Mono M7",
    "anycubic/photon-mono-m7-max": "Anycubic Photon Mono M7 Max",
    "anycubic/photon-mono-m7-pro": "Anycubic Photon Mono M7 Pro",
    "anycubic/photon-mono-se": "Anycubic Photon Mono SE",
    "anycubic/photon-mono-x": "Anycubic Photon Mono X",
    # The Mono X 6K and the M3 Plus are one printer here; the 6K file is the one we keep.
    "anycubic/photon-mono-x-6k": "Anycubic Photon Mono X 6K / M3 Plus",
    "anycubic/photon-mono-x-6ks": "Anycubic Photon Mono X 6Ks",
    "anycubic/photon-mono-x2": "Anycubic Photon Mono X2",
    "anycubic/photon-p1": "Anycubic Photon P1",
    "anycubic/photon-ultra": "Anycubic Photon Ultra",
    "elegoo/jupiter": "Elegoo Jupiter",
    "elegoo/jupiter-se": "Elegoo Jupiter SE",
    "elegoo/mars-2": "Elegoo Mars 2",
    "elegoo/mars-2-pro": "Elegoo Mars 2 Pro",
    "elegoo/mars-3": "Elegoo Mars 3",
    "elegoo/mars-3-pro": "Elegoo Mars 3 Pro",
    "elegoo/mars-4": "Elegoo Mars 4",
    "elegoo/mars-4-dlp": "Elegoo Mars 4 DLP",
    "elegoo/mars-4-max": "Elegoo Mars 4 Max",
    "elegoo/mars-4-ultra": "Elegoo Mars 4 Ultra",
    "elegoo/mars-5": "Elegoo Mars 5",
    "elegoo/mars-5-ultra": "Elegoo Mars 5 Ultra",
    "elegoo/saturn-2": "Elegoo Saturn 2",
    "elegoo/saturn-3": "Elegoo Saturn 3",
    "elegoo/saturn-3-ultra": "Elegoo Saturn 3 Ultra",
    "elegoo/saturn-4": "Elegoo Saturn 4",
    "elegoo/saturn-4-ultra": "Elegoo Saturn 4 Ultra",
    "elegoo/saturn-4-ultra-16k": "Elegoo Saturn 4 Ultra 16K",
    "uniformation/gktwo": "UniFormation GKtwo",
    "uniformation/gk3": "UniFormation GK3",
    "uniformation/gk3-pro": "UniFormation GK3 Pro",
    "uniformation/gk3-ultra": "UniFormation GK3 Ultra",
}

# Remarks inside the names, and the note each becomes.
REMARKS = [
    (r"-?\s*\(use extra heavy support\)", "Siraya Tech suggests extra heavy supports."),
    (r"-?\s*50um\s*-\s*80 light", "Set the printer's light to 80 %."),
    (r"-?\s*50um\*1", ""),
    (r"-?\s*50um", ""),
]

# Words in a name and the colour the preview shows for them, first match wins.
COLOURS = [
    ("glow", (196, 226, 170)),
    ("purple", (120, 70, 150)),
    ("royal blu", (40, 70, 170)),
    ("true blue", (50, 90, 190)),
    ("emerald", (60, 150, 150)),
    ("aqua", (120, 160, 165)),
    ("navy", (70, 80, 100)),
    ("clear", (178, 200, 214)),
    ("ultra white", (236, 236, 232)),
    ("mecha white", (226, 226, 222)),
    ("creamy", (230, 220, 196)),
    ("black", (50, 52, 58)),
    ("dark grey", (80, 84, 90)),
    ("grey", (140, 148, 160)),
    ("white", (226, 226, 222)),
]


def tidy(name):
    """One spelling per resin, and the remark split off as a note."""
    note = ""
    for pattern, text in REMARKS:
        if re.search(pattern, name, re.I):
            name = re.sub(pattern, "", name, flags=re.I)
            note = note or text
    name = re.sub(r"^BLU\b", "Blu", name)
    name = re.sub(r"\(\s*", "(", name)
    name = re.sub(r"\s*\)", ")", name)
    name = re.sub(r"\s*/\s*", "/", name)
    name = name.replace("Metal Gr)", "Metal Grey)").replace("Metal Gr", "Metal Grey") if name.endswith("Metal Gr") else name
    name = name.replace("Simple (Grey/Clear/Smoky Black)", "Simple (Clear/Grey/Smoky Black)")
    name = name.replace("Blu (Nylon Black)", "Blu Nylon Black").replace("Blu (Nylon Mecha)", "Blu Nylon Mecha")
    name = name.replace("Clear V2/Emerald Blue", "Clear V2, Emerald Blue")
    if name.count("(") > name.count(")"):
        name += ")"
    return " ".join(name.split()).strip(" -"), note


def colour(name):
    low = name.lower()
    inner = low[low.find("(") :] if "(" in low else low
    for word, rgb in COLOURS:
        if word in inner:
            return rgb
    for word, rgb in COLOURS:
        if word in low:
            return rgb
    return (140, 148, 160)


def number(x):
    return f"{x:g}"


def main():
    root = Path(sys.argv[1])
    print("# Siraya Tech's tested settings, from the Open Resin Alliance's df-plugin-sirayatech (MIT).")
    print("# Made by scripts/siraya-resins.py; don't edit by hand.")
    print("# printer\tresin\tlayer height mm\texposure s\tbottom exposure s\tcost per litre\tcolour\tnote")
    for key, printer in PRINTERS.items():
        seen = set()
        for m in json.loads((root / "materials" / f"{key}.json").read_text()):
            if m.get("brand") != "Siraya Tech" or m["name"].startswith("Standard Resin"):
                continue
            name, note = tidy(m["name"])
            if name in seen:
                # A second setting for the same resin (another support or light remark) keeps its remark in the name.
                name = f"{name}, {note.rstrip('.').lower()}" if note else name
                if name in seen:
                    continue
            seen.add(name)
            cost = m["bottlePrice"] * 1000.0 / m["bottleCapacityMl"]
            r, g, b = colour(name)
            row = [printer, f"Siraya Tech {name}", number(m["layerHeightMm"]), number(m["normalExposureSec"]), number(m["bottomExposureSec"]), number(round(cost, 2)), f"{r},{g},{b}", note]
            print("\t".join(row))


if __name__ == "__main__":
    main()
