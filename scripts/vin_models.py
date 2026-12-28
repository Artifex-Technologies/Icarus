#!/usr/bin/env python3
"""Makes crates/icarus-obd/vin_models.txt from NHTSA's public vPIC database.

    python3 -I scripts/vin_models.py vPICList_lite_YYYY_MM.plain.zip > crates/icarus-obd/vin_models.txt

The file is from https://vpic.nhtsa.dot.gov/downloads/ ("plain", a PostgreSQL dump in a zip). It is read as text and nothing
in it is run. Only cars, SUVs, vans and pickups of the makes below are kept, model years 1996 to now.
"""

import collections
import io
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
FIRST = 1996
TABLES = {"wmi", "wmi_make", "make", "model", "make_model", "wmi_vinschema", "pattern"}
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
                if at != "pattern" or row[3] == MODEL:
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


def main():
    path = sys.argv[1]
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
    for r in t["pattern"]:
        keys[r[1]].append((r[2], r[4]))
    wmi = {r[0]: r[1] for r in t["wmi"] if len(r[1]) == 3 and r[4] in CAR_TYPES}

    found = collections.defaultdict(set)
    left = collections.Counter()
    for r in t["wmi_vinschema"]:
        if r[1] not in wmi:
            continue
        a, b = int(r[3]), min(last, int(r[4]) if r[4].isdigit() else last)
        ys = range(max(a, FIRST), b + 1)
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

    print(
        "# Which model a VIN means, from NHTSA's public vPIC database (https://vpic.nhtsa.dot.gov/downloads/), made by\n"
        "# scripts/vin_models.py; no vehicle's VIN is in it. \"=WMI MAKE\" is the maker's code (positions 1-3) and the make; the lines\n"
        "# under it are RULE YEARS MODEL. A rule is for positions 4 on: * is any character, [A-CX] is one of A, B, C or X, and what\n"
        "# follows a | is for positions 10 on. A VIN that nothing here fits has no model: it is then unknown, never guessed."
    )
    head = None
    for (w, who, k, m), ys in sorted(found.items()):
        if head != (w, who):
            head = (w, who)
            print(f"={w} {who}")
        print(f"{k} {years(ys)} {m}")
    print(f"{len(found)} rules; left out: {dict(left)}", file=sys.stderr)


main()
