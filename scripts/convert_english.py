"""Rebuild or check the bundled English word list using only local files."""

import argparse
import gzip
import hashlib
from pathlib import Path
import re

from convert_cedict import weight_for


DATA_DIR = Path(__file__).resolve().parents[1] / "data" / "english"
SOURCE = DATA_DIR / "frequencywords-2018-en-50k.txt.gz"
SOURCE_SHA256 = "5351ff405b1126ef555791dd4d9798a48e3e9a501a9fc481a9da957752cfb458"
OUTPUT = DATA_DIR / "words.tsv"
ASCII_WORD = re.compile(rb"[a-z]+")
SHORT_WORDS = set(b"""
    a i ad ah am an as at aw ax ay be by do eh em er ex go ha he hi ho id if
    in is it lo ma me mi mu my no nu of oh ok om on or ow ox pa pi re sh
    so ta ti to uh um un up us we ye yo
""".split())
# Scale the English corpus to the expected English input share in Chinese mode.
ENGLISH_REFERENCE_TOKENS = 500_000


def build_word_list():
    with gzip.open(SOURCE, "rb") as archive:
        source = archive.read()
    if hashlib.sha256(source).hexdigest() != SOURCE_SHA256:
        raise ValueError("upstream SHA-256 mismatch")

    frequencies = {}
    total = 0
    for line in source.splitlines():
        word, count = line.rsplit(b" ", 1)
        count = int(count)
        total += count
        if ASCII_WORD.fullmatch(word) and (len(word) >= 3 or word in SHORT_WORDS):
            frequencies[word] = max(frequencies.get(word, 0), count)

    ordered = sorted(frequencies, key=lambda word: (-frequencies[word], word))
    return b"".join(
        word + b"\t%d\n" % weight_for(frequencies[word] * ENGLISH_REFERENCE_TOKENS // total)
        for word in ordered
    )


def validate(data):
    if not data.endswith(b"\n"):
        raise ValueError("missing final LF")
    words = []
    previous_weight = 52
    for line in data.splitlines():
        word, weight = line.split(b"\t")
        if not ASCII_WORD.fullmatch(word) or not 10 <= int(weight) <= previous_weight:
            raise ValueError("expected lowercase ASCII words with descending weights")
        words.append(word)
        previous_weight = int(weight)
    if len(set(words)) != len(words):
        raise ValueError("duplicate word")
    if b"next" not in words:
        raise ValueError("required entry 'next' is missing")
    return len(words), words.index(b"next") + 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true", help="regenerate words.tsv")
    args = parser.parse_args()
    try:
        expected = build_word_list()
        actual = expected if args.write else OUTPUT.read_bytes()
        count, next_rank = validate(actual)
        if actual != expected:
            raise ValueError("words.tsv differs from the reproducible frequency-ordered list")
        if args.write:
            OUTPUT.write_bytes(actual)
    except (OSError, EOFError, ValueError) as error:
        parser.exit(1, f"FAIL: {error}\n")

    print(f"OK: {count} words, next rank {next_rank}, SHA-256 {hashlib.sha256(actual).hexdigest()}")


if __name__ == "__main__":
    main()
