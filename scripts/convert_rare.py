"""Rebuild the offline component index from the snapshots in data/rare."""

import argparse
from collections import Counter, deque
from hashlib import sha256
from io import BytesIO
from itertools import product
import json
from pathlib import Path
import re
import unicodedata
from zipfile import ZipFile


DATA = Path(__file__).resolve().parents[1] / "data" / "rare"
SNAPSHOT_HASHES = {
    "source/cjk-decomp.txt": "5accf5661dd509d4bc5966afaeb7f763231a39f23b00acda89d6c040740b8ab6",
    "source/Unihan.zip": "f7a48b2b545acfaa77b2d607ae28747404ce02baefee16396c5d2d7a8ef34b5e",
    "LICENSE-Apache-2.0.txt": "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30",
    "LICENSE-Unicode.txt": "e7a93b009565cfce55919a381437ac4db883e9da2126fa28b91d12732bc53d96",
}
MAX_EXPANSIONS = 4
MAX_PARTS = 8
TOKEN = re.compile(r"(?:[^\x00-\x7f]|[0-9]{5})")
RELATION = re.compile(r"([^:]+):([a-z0-9]+)(?:/([a-z]))?\(([^()]*)\)")
PINYIN = re.compile(r"[a-z]{1,6}")
DOUBLED = {
    "ra", "rd", "rrefd", "rrefl", "rrefr", "rrotd", "rrotr", "rrotu",
    "rs", "rsb", "rsbr", "rst", "rstl",
}


def load_readings(raw):
    with ZipFile(BytesIO(raw)) as archive:
        lines = archive.read("Unihan_Readings.txt").decode("utf-8").splitlines()

    readings = {}
    for line in lines:
        if not line or line.startswith("#"):
            continue
        codepoint, field, value = line.split("\t")
        if field != "kMandarin":
            continue
        syllables = []
        for spelling in value.split():
            letters = unicodedata.normalize("NFD", spelling.lower()).replace("u\u0308", "v")
            syllable = "".join(letter for letter in letters if not unicodedata.combining(letter))
            if not PINYIN.fullmatch(syllable):
                raise ValueError(f"Unexpected kMandarin spelling at {codepoint}: {spelling}")
            syllables.append(syllable)
        readings[chr(int(codepoint.removeprefix("U+"), 16))] = tuple(dict.fromkeys(syllables))
    return readings


def load_relations(raw):
    relations = {}
    skipped = Counter()
    for number, line in enumerate(raw.decode("utf-8").splitlines(), 1):
        match = RELATION.fullmatch(line)
        if match is None:
            raise ValueError(f"Invalid CJK decomposition on line {number}")
        head, kind, join, constituents = match.groups()
        parts = tuple(constituents.split(",")) if constituents else ()
        if any(not TOKEN.fullmatch(token) for token in (head, *parts)) or head in relations:
            raise ValueError(f"Invalid or duplicate CJK token on line {number}")

        if kind == "rsq" or (kind, join) == ("r", "a"):
            skipped[kind if join is None else f"{kind}/{join}"] += 1
            parts = ()
        elif kind in DOUBLED or re.fullmatch(r"r[3-5][a-z]+", kind):
            if len(parts) != 1:
                raise ValueError(f"Expected one repeated component on line {number}")
            parts *= 2 if kind in DOUBLED else int(kind[1])
        elif kind.startswith("r") and not kind.startswith(("ref", "rot")):
            raise ValueError(f"Unrecognized repetition kind on line {number}: {kind}")
        relations[head] = parts
    return relations, dict(skipped)


def signatures(character, parts, relations, readings):
    found = {}
    pending = deque([(parts, 0)])
    seen = {parts}
    while pending:
        current, expansions = pending.popleft()
        options = [readings.get(part, ()) for part in current]
        for syllables in product(*options):
            found.setdefault(" ".join(syllables), expansions)
        if expansions == MAX_EXPANSIONS:
            continue
        for index, part in enumerate(current):
            children = relations.get(part)
            if not children or len(current) + len(children) - 1 > MAX_PARTS:
                continue
            expanded = current[:index] + children + current[index + 1:]
            if expanded not in seen and character not in expanded:
                seen.add(expanded)
                pending.append((expanded, expansions + 1))
    return found


def convert():
    snapshots = {}
    for name, expected in SNAPSHOT_HASHES.items():
        raw = (DATA / name).read_bytes()
        if sha256(raw).hexdigest() != expected:
            raise ValueError(f"Unexpected SHA-256 for {name}")
        snapshots[name] = raw

    relations, skipped_relations = load_relations(snapshots["source/cjk-decomp.txt"])
    readings = load_readings(snapshots["source/Unihan.zip"])
    rows = []
    counts = Counter(without_usable_decomposition=0)
    for character, parts in relations.items():
        if len(character) != 1:
            counts["intermediate_ids"] += 1
        elif character not in readings:
            counts["without_candidate_reading"] += 1
        elif not parts or character in parts or len(parts) > MAX_PARTS:
            counts["without_usable_decomposition"] += 1
        else:
            matches = signatures(character, parts, relations, readings)
            if not matches:
                counts["without_readable_signature"] += 1
                continue
            counts["indexed_characters"] += 1
            outside_basic_block = not 0x4E00 <= ord(character) <= 0x9FFF
            for signature, expansions in matches.items():
                counts["expanded_rows" if expansions else "direct_rows"] += 1
                rows.append(
                    (signature.replace(" ", ""), expansions, outside_basic_block, character, signature)
                )

    rows.sort()
    index = "".join(
        f"{signature}\t{character}\t{readings[character][0]}\n"
        for _, _, _, character, signature in rows
    ).encode("utf-8")
    report = {
        "source_sha256": SNAPSHOT_HASHES,
        "source_relations": len(relations),
        "source_kmandarin_characters": len(readings),
        "skipped_unclear_repetition_relations": skipped_relations,
        "max_component_expansions": MAX_EXPANSIONS,
        "max_components": MAX_PARTS,
        "counts": dict(counts),
        "rows": len(rows),
        "continuous_keys": len({key for key, *_ in rows}),
        "index_sha256": sha256(index).hexdigest(),
    }
    return index, report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="Verify the shipped files byte for byte")
    args = parser.parse_args()
    index, report = convert()
    files = {
        "components.tsv": index,
        "manifest.json": (json.dumps(report, indent=2, sort_keys=True) + "\n").encode("utf-8"),
    }
    for name, contents in files.items():
        path = DATA / name
        if args.check:
            if not path.is_file() or path.read_bytes() != contents:
                raise SystemExit(f"{name} differs from the offline conversion")
        else:
            path.write_bytes(contents)
    print(
        f"source={report['source_relations']} rows={report['rows']} "
        f"characters={report['counts']['indexed_characters']} keys={report['continuous_keys']} "
        f"SHA-256={report['index_sha256']}"
    )


if __name__ == "__main__":
    main()
