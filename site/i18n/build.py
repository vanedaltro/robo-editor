#!/usr/bin/env python3
"""Makes the page in every language: build.py SITE

index.html and robot-builder.html are the English pages. fr.json and the others give,
for each piece of the text of index.html, the same in their language. Those named after
another page add what only that page says. Stops if a piece has no translation, or if a
translation belongs to text that is gone."""
import html.parser, json, re, sys
from pathlib import Path

HOME = "https://vanedaltro.github.io/robo-editor/"
LANGUAGES = {"fr": "fr", "pt-br": "pt-BR", "es": "es"}
# Names and code, which are the same everywhere.
SAME = {"Solder", "Solder:", "GitHub", "ESP32", "GPIO4", "GPIO25", "GND", "GPIO4, 3 s", "GPIO25, 2 ms", "1 µs",
        "EN", "FR", "PT", "ES", "English", "Français", "Português (Brasil)", "Español"}


class Pieces(html.parser.HTMLParser):
    """The text a reader meets, without code."""
    def __init__(self, page):
        super().__init__()
        self.code, self.found = 0, []
        self.feed(page)

    def handle_starttag(self, tag, attrs):
        self.code += tag in ("code", "pre", "script")
        for name, value in attrs:
            if name in ("alt", "aria-label", "title") or name.startswith(("data-play", "data-pause", "data-again")):
                self.found.append(value)
            elif name == "content" and " " in value and "width=" not in value:
                self.found.append(value)

    def handle_endtag(self, tag):
        self.code -= tag in ("code", "pre", "script")

    def handle_data(self, data):
        if not self.code:
            self.found.append(data)


def translate(page, words, shared, folder, code, name):
    wrong = []
    # A mark for each piece, so that no translation is translated again.
    done = []
    words = shared | words
    for english in sorted(words, key=len, reverse=True):
        here = re.escape(english)
        if english.startswith("<!--"):
            pattern = f"(){here}()"
        else:
            pattern = f'(>\\s*|="){here}(?=(\\s*<|"))'
        done.append(words[english])
        page, n = re.subn(pattern, lambda m, i=len(done) - 1: f"{m[1]}\x00{i}\x00", page)
        if not n and english not in shared:
            wrong.append(f"not on the page: {english}")
    bare = re.sub("\x00\\d+\x00", "", page)
    for piece in {p.strip() for p in Pieces(bare).found}:
        if re.search(r"[A-Za-z]", piece) and piece not in SAME:
            wrong.append(f"no translation: {piece}")
    if wrong:
        sys.exit("\n".join(f"{folder}: {w}" for w in wrong))
    page = re.sub("(=\")?\x00(\\d+)\x00", lambda m: (m[1] or "") + (done[int(m[2])].replace('"', "&quot;") if m[1] else done[int(m[2])]), page)

    page = page.replace('<html lang="en">', f'<html lang="{code}">')
    page = page.replace(f'canonical" href="{HOME}{name}"', f'canonical" href="{HOME}{folder}/{name}"').replace(f'og:url" content="{HOME}{name}"', f'og:url" content="{HOME}{folder}/{name}"')
    page = page.replace(' aria-current="page"', "").replace(f'<a href="{folder}/{name}" ', f'<a href="{folder}/{name}" aria-current="page" ')
    page = page.replace('<a href="./" hreflang', '<a href="../" hreflang')
    return re.sub(r'(href|src)="(?!https?:|#|\.)', r'\1="../', page)


site = Path(sys.argv[1])
here = Path(__file__).parent
for folder, code in LANGUAGES.items():
    home = json.loads((here / f"{folder}.json").read_text(encoding="utf-8"))
    (site / folder).mkdir(exist_ok=True)
    for page in sorted(site.glob("*.html")):
        own = here / f"{page.stem}.{folder}.json"
        words, shared = (home, {}) if page.name == "index.html" else (json.loads(own.read_text(encoding="utf-8")), home)
        name = "" if page.name == "index.html" else page.name
        (site / folder / page.name).write_text(translate(page.read_text(encoding="utf-8"), words, shared, folder, code, name), encoding="utf-8")
