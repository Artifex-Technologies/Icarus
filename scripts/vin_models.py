#!/usr/bin/env python3
"""Makes crates/icarus-obd/vin_models.txt and vin_engines.txt from NHTSA's public vPIC database.

    python3 -I scripts/vin_models.py vPICList_lite_YYYY_MM.plain.zip crates/icarus-obd

The file is from https://vpic.nhtsa.dot.gov/downloads/ ("plain", a PostgreSQL dump in a zip). It is read as text and nothing
in it is run. Only cars, SUVs, vans and pickups of the makes below are kept, model years 1996 to now.
"""

import collections
import io
import os
import re
import sys
import zipfile

# NHTSA's make: the make as OBDb names it
MAKES = {
    m.lower(): m
    for m in (
        "Acura,Alfa Romeo,Aston Martin,Audi,Bentley,BMW,Buick,Cadillac,Chevrolet,Chrysler,Dodge,Eagle,Ferrari,FIAT,Fisker,Ford,"
        "Genesis,Geo,GMC,Honda,Hummer,Hyundai,INFINITI,Isuzu,Jaguar,Jeep,Kia,Lamborghini,Land Rover,Lexus,Lincoln,Lotus,Lucid,"
        "Maserati,Maybach,Mazda,McLaren,Mercedes-Benz,Mercury,MINI,Mitsubishi,Nissan,Oldsmobile,Plymouth,Polestar,Pontiac,"
        "Porsche,Ram,Rivian,Rolls-Royce,Saab,Saturn,Scion,smart,Subaru,Suzuki,Tesla,Toyota,VinFast,Volkswagen,Volvo"
    ).split(",")
}
CAR_TYPES = {"2", "3", "7"}  # passenger car, truck, multipurpose passenger vehicle
MODEL = "28"  # vPIC's element number of the model
# the elements of vin_engines.txt: vPIC's number: (the letter in the table, vPIC's table of the words, the words kept)
WORDS = {
    "body": {
        "Convertible/Cabriolet": "convertible",
        "Coupe": "coupe",
        "Hatchback/Liftback/Notchback": "hatchback",
        "Minivan": "minivan",
        "Pickup": "pickup",
        "Roadster": "roadster",
        "Sedan/Saloon": "sedan",
        "Sport Utility Vehicle [SUV]/Multipurpose Vehicle [MPV]": "SUV",
        "Crossover Utility Vehicle [CUV]": "crossover",
        "Van": "van",
        "Cargo Van": "van",
        "Sport Utility Truck [SUT]": "pickup",
        "Wagon": "wagon",
    },
    "drive": {
        "FWD/Front-Wheel Drive": "FWD",
        "RWD/Rear-Wheel Drive": "RWD",
        "AWD/All-Wheel Drive": "AWD",
        "4WD/4-Wheel Drive/4x4": "4WD",
        "4x2": "2WD",
    },
    "fuel": {
        "Gasoline": "gasoline",
        "Diesel": "diesel",
        "Electric": "electric",
        "Flexible Fuel Vehicle (FFV)": "flex-fuel",
        "Compressed Natural Gas (CNG)": "natural gas",
        "Fuel Cell": "hydrogen",
    },
    "layout": {"In-Line": "I", "V-Shaped": "V", "W Shaped": "W", "Horizontally opposed (boxer)": "H", "Rotary": "rotary"},
    "turbo": {"Yes": "turbo", "No": "no turbo"},
}
PARTS = {
    "5": ("b", "bodystyle", WORDS["body"]),
    "9": ("c", None, None),
    "11": ("m", None, 0.001),  # cubic centimeters
    "12": ("m", None, 0.016387064),  # cubic inches
    "13": ("l", None, 1),
    "15": ("d", "drivetype", WORDS["drive"]),
    "24": ("f", "fueltype", WORDS["fuel"]),
    "64": ("s", "engineconfiguration", WORDS["layout"]),
    "135": ("t", "turbo", WORDS["turbo"]),
}
FIRST = 1996
TABLES = {"wmi", "wmi_make", "make", "model", "make_model", "wmi_vinschema", "pattern"}
TABLES |= {p[1] for p in PARTS.values() if p[1]}
ONE = r"(?:\*|[A-Z0-9]|\[(?:[A-Z0-9](?:-[A-Z0-9])?)+\])"
KEY = re.compile(ONE + r"{1,5}(?:\|" + ONE + r"{1,8})?")  # positions 4-8, and after a | from position 10 on


def tables(path):
    out = {t: [] for t in TABLES}
    at = None
    last = FIRST
    with zipfile.ZipFile(path) as z:
        name = next(n for n in z.namelist() if n.endswith(".sql"))
        for line in io.TextIOWrapper(z.open(name), "utf-8", errors="replace"):
            if at is None:
                if line.startswith("COPY "):
                    at = line.split()[1].split(".")[-1].strip('"').lower()
            elif line.startswith("\\."):
                at = None
            elif at in TABLES:
                row = line.rstrip("\n").split("\t")
                if at != "pattern" or row[3] == MODEL or row[3] in PARTS:
                    out[at].append(row)
                if at == "wmi_vinschema":
                    last = max([last] + [int(row[3])])
    return out, last


def years(ys):
    out, run = [], []
    for y in sorted(ys) + [None]:
        if run and y != run[-1] + 1:
            out.append(str(run[0]) if len(run) == 1 else f"{run[0]}-{run[-1]}")
            run = []
        run.append(y)
    return ",".join(out)


def spelled(name):
    """PRIUS is Prius, LAND CRUISER is Land Cruiser; BRZ, GX and 4Runner stay."""
    return " ".join(w.capitalize() if re.fullmatch("[A-Z]{4,}", w) else w for w in name.split())


def number(v, liters):
    """A count, or a size in liters to one decimal (2.0 as 2) when `liters` makes it one; None for no number."""
    try:
        n = float(v) * (liters or 1)
        return f"{n:.1f}".removesuffix(".0") if 0 < n < 30 else None
    except ValueError:
        return None


def main():
    path, folder = sys.argv[1:3]
    t, last = tables(path)
    make = {r[0]: r[1].strip() for r in t["make"]}
    model = {r[0]: spelled(r[1]) for r in t["model"]}
    makes_of_wmi = collections.defaultdict(set)
    for w, m in t["wmi_make"]:
        makes_of_wmi[w].add(make.get(m, "").lower())
    makes_of_model = collections.defaultdict(set)
    for r in t["make_model"]:
        makes_of_model[r[2]].add(make.get(r[1], "").lower())
    keys = collections.defaultdict(list)
    words = {p[1]: {r[0]: r[1].strip() for r in t[p[1]]} for p in PARTS.values() if p[1]}
    parts = collections.defaultdict(list)
    for r in t["pattern"]:
        if r[3] == MODEL:
            keys[r[1]].append((r[2], r[4]))
        else:
            letter, table, kept = PARTS[r[3]]
            value = kept.get(words[table].get(r[4])) if table else number(r[4], kept)
            # a value this table has no word for counts too: it must not leave another one alone and so look certain
            parts[r[1]].append((r[2], letter, value or "?"))
    wmi = {r[0]: r[1] for r in t["wmi"] if len(r[1]) == 3 and r[4] in CAR_TYPES}

    found = collections.defaultdict(set)
    engines = collections.defaultdict(set)
    left = collections.Counter()
    for r in t["wmi_vinschema"]:
        if r[1] not in wmi:
            continue
        a, b = int(r[3]), min(last, int(r[4]) if r[4].isdigit() else last)
        ys = range(max(a, FIRST), b + 1)
        for k, letter, value in parts[r[2]] if ys and makes_of_wmi[r[1]] & MAKES.keys() else ():
            k = re.sub(r"\*+$", "", k) or "*"
            if KEY.fullmatch(k):
                engines[(wmi[r[1]], k, letter, value)].update(ys)
        for k, m in keys[r[2]] if ys else ():
            who = makes_of_model[m] & makes_of_wmi[r[1]]
            if len(who) != 1:
                left["another make's model" if not who else "two makes' model"] += 1
                continue
            who = MAKES.get(next(iter(who)))
            if not who:
                continue
            name = model[m]
            if name.startswith("Scion "):  # listed as Toyota's
                who, name = "Scion", name[6:]
            k = re.sub(r"\*+$", "", k) or "*"
            if not KEY.fullmatch(k):
                left["a rule of another shape: " + k] += 1
                continue
            found[(wmi[r[1]], who, k, name)].update(ys)

    with open(os.path.join(folder, "vin_models.txt"), "w") as f:
        f.write(
            "# Which model a VIN means, from NHTSA's public vPIC database (https://vpic.nhtsa.dot.gov/downloads/), made by\n"
            "# scripts/vin_models.py; no vehicle's VIN is in it. \"=WMI MAKE\" is the maker's code (positions 1-3) and the make; the lines\n"
            "# under it are RULE YEARS MODEL. A rule is for positions 4 on: * is any character, [A-CX] is one of A, B, C or X, and what\n"
            "# follows a | is for positions 10 on. A VIN that nothing here fits has no model: it is then unknown, never guessed.\n"
        )
        head = None
        for (w, who, k, m), ys in sorted(found.items()):
            if head != (w, who):
                head = (w, who)
                f.write(f"={w} {who}\n")
            f.write(f"{k} {years(ys)} {m}\n")

    lines = collections.defaultdict(list)
    for (w, k, letter, value), ys in sorted(engines.items()):
        lines[(w, k, years(ys))].append(letter + value)
    with open(os.path.join(folder, "vin_engines.txt"), "w") as f:
        f.write(
            "# What a VIN says of the engine, the body and the drive, from the same database and made by the same script as\n"
            "# vin_models.txt, with the same rules. \"=WMI\", then RULE YEARS and what it means, each after its letter: b body, c cylinders,\n"
            "# d driven wheels, f fuel, l liters, m liters worked out from cubic inches or centimeters, s how the cylinders stand (I, V, W, H flat, rotary), t turbo; ? is one Icarus has no word for.\n"
        )
        head = None
        for (w, k, ys), said in sorted(lines.items()):
            if head != w:
                head = w
                f.write(f"={w}\n")
            f.write(f"{k} {ys} {';'.join(said)}\n")
    print(f"{len(found)} model rules, {len(lines)} engine rules; left out: {dict(left)}", file=sys.stderr)


main()
