"""Build the default lexicon from the bundled snapshots. See data/README.md."""

import argparse
from collections import defaultdict
from hashlib import sha256
from io import BytesIO
from pathlib import Path
import re
from tempfile import NamedTemporaryFile
from zipfile import ZipFile

DATA = Path(__file__).resolve().parents[1] / "data"
SOURCE_HASHES = {
    "cedict.zip": "cf0868732d9ef0812d2b40daf0a5422518e8091055cbcc8bb82b08d3096122b4",
    "SUBTLEX-CH.zip": "cced9cb382914b93956a24fd06c10de709d351ff4501ac94c9ab136004421f07",
    "rime-pinyin-simp.dict.yaml": "e341598343a0f0f2035bb1aafc34a7f3bb7887deeecb3f60796262aaa2983e6b",
}
HAN = re.compile(r"[\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff\U00020000-\U000323af]+")
READING = re.compile(r"[a-z]+[1-5](?: [a-z]+[1-5])*")
TONELESS = re.compile(r"[a-z]+(?: [a-z]+)*")
VARIANT = re.compile(r"/(?:old |archaic |ancient )?variant of ")


def read_snapshot(name):
    data = (DATA / name).read_bytes()
    if sha256(data).hexdigest() != SOURCE_HASHES[name]:
        raise ValueError(f"Unexpected snapshot for {name}")
    return data


def read_cedict():
    with ZipFile(BytesIO(read_snapshot("cedict.zip"))) as archive:
        lines = archive.read("cedict_ts.u8").decode("utf-8").splitlines()

    rows = {}
    total = skipped = 0
    for line in lines:
        if not line or line.startswith("#"):
            continue
        total += 1
        head, reading = line.split(" [", 1)
        trad, simp = head.split()
        py, definitions = reading.split("]", 1)
        py = py.lower().replace("u:", "v").replace("ü", "v")
        if not (HAN.fullmatch(simp) and HAN.fullmatch(trad) and READING.fullmatch(py)):
            skipped += 1
            continue
        row = (re.sub("[1-5]", "", py), simp, trad)
        rows[row] = rows.get(row, True) and bool(VARIANT.match(definitions.lstrip()))

    print(f"cedict={total} skipped={skipped} duplicates={total - skipped - len(rows)} base={len(rows)}")
    return rows


def read_subtlex():
    with ZipFile(BytesIO(read_snapshot("SUBTLEX-CH.zip"))) as archive:
        tables = []
        for name in ("SUBTLEX-CH-WF", "SUBTLEX-CH-CHR"):
            lines = archive.read(name).decode("gb18030").splitlines()[3:]
            counts = {}
            for line in lines:
                word, count, *_ = line.split("\t")
                if HAN.fullmatch(word):
                    counts[word] = int(count)
            tables.append(counts)
    return tables


def read_rime():
    text = read_snapshot("rime-pinyin-simp.dict.yaml").decode("utf-8")
    _, body = text.split("\n...\n", 1)
    words = defaultdict(dict)
    for line in body.splitlines():
        if not line or line.startswith("#"):
            continue
        word, pinyin, count = line.split("\t")
        pinyin = pinyin.replace("ü", "v").replace("u:", "v")
        if HAN.fullmatch(word) and TONELESS.fullmatch(pinyin):
            words[word][pinyin] = max(words[word].get(pinyin, 0), int(count))
    return words


def supplement(rows, rime, word_counts):
    words = {word for _, word, _ in rows}
    pronunciations = defaultdict(set)
    spellings = defaultdict(set)
    for (pinyin, simp, trad), variant in rows.items():
        if len(simp) == len(trad) == 1 and not variant:
            pronunciations[simp, pinyin].add(trad)
            spellings[simp].add(trad)

    additions = {}
    for word, readings in rime.items():
        if len(word) > 4 or (len(word) > 1 and word in words):
            continue
        for pinyin, count in readings.items():
            syllables = pinyin.split()
            if len(syllables) != len(word) or (word_counts.get(word, 0) < 10 and count < 100):
                continue
            mappings = [
                pronunciations.get((ch, py), spellings.get(ch, ()))
                for ch, py in zip(word, syllables)
            ]
            if all(len(forms) == 1 for forms in mappings):
                trad = "".join(next(iter(forms)) for forms in mappings)
                row = (pinyin, word, trad)
                if row not in rows:
                    additions[row] = False
    return additions


def weight_for(count):
    # Keep defaults on the same scale as account weights and per-commit learning.
    value = count + 1
    exponent = value.bit_length() - 1
    half_step = 2 * value >= 3 * (1 << exponent)
    return min(52, 10 + 2 * exponent + half_step)


def convert():
    rows = read_cedict()
    rime = read_rime()
    word_counts, char_counts = read_subtlex()
    additions = supplement(rows, rime, word_counts)
    rows.update(additions)
    usages = defaultdict(set)
    standard = set()
    for (pinyin, word, _), variant in rows.items():
        usages[word].add(pinyin)
        if not variant:
            standard.add((pinyin, word))

    weights = {}
    for word, readings in usages.items():
        hints = rime.get(word, {})
        total = sum(hints.get(reading, 0) for reading in readings)
        for pinyin in readings:
            hint = hints.get(pinyin, 0)
            if word in word_counts:
                # Include occurrences inside words before splitting across readings.
                count = word_counts[word]
                if len(word) == 1:
                    count += char_counts.get(word, 0) // 100
                if total:
                    count = count * hint // total if hint else count // (16 * len(readings))
                else:
                    count //= len(readings)
            else:
                count = max(hint // 10, char_counts.get(word, 0) // (20 * len(readings)))
            weights[pinyin, word] = weight_for(count)

    output = []
    for row in sorted(rows):
        key = row[:2]
        weight = weights[key]
        if rows[row] and key in standard:
            weight -= 8
        output.append("\t".join((*row, str(weight))))

    print(f"subtlex_words={len(word_counts)} additions={len(additions)} "
          f"added_char_readings={sum(len(word) == 1 for _, word, _ in additions)} "
          f"weighted_pairs={sum(weight > 10 for weight in weights.values())} rows={len(rows)}")
    return ("\n".join(output) + "\n").encode("utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="Compare without writing")
    args = parser.parse_args()
    output = DATA / "lexicon.tsv"
    result = convert()
    print("SHA-256", sha256(result).hexdigest())
    if args.check:
        if output.read_bytes() != result:
            raise SystemExit("lexicon.tsv differs from conversion")
    else:
        temp = NamedTemporaryFile(dir=DATA, delete=False)
        pending = Path(temp.name)
        try:
            with temp:
                temp.write(result)
            pending.replace(output)
        finally:
            pending.unlink(missing_ok=True)
