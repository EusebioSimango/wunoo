#!/usr/bin/env python3
"""Collects all that people read in the apps, for lang/*.po. What is translated already stays; what no app
says any more goes; what is new stands there with an empty msgstr.

    scripts/words.py            brings the files up to date, and says what is missing
    scripts/words.py --check    only says it, and fails if something is
"""
import json, pathlib, re, sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
TEXT = r'"((?:[^"\\]|\\.)*)"'
# Slint, Rust, the extension of the browser, Kotlin and Swift, each as it says that something is for people.
KINDS = [
    ("crates/wunoo-desktop/ui", "*.slint", rf"@tr\(\s*{TEXT}"),
    ("crates/wunoo-core/src", "*.rs", rf"\b(?:say|also)!\(\s*{TEXT}"),
    ("crates/wunoo-desktop/src", "*.rs", rf"\bsay!\(\s*{TEXT}"),
    ("apps/browser-extension", "*.js", rf"\bsay\(\s*{TEXT}"),
    ("apps/android/app/src/main/java", "*.kt", rf"\bsay\(\s*{TEXT}"),
    ("apps/ios/Wunoo", "*.swift", rf"\bsay\(\s*{TEXT}"),
]


SAID = {}


def collect():
    found = {}
    for folder, files, what in KINDS:
        for f in sorted((ROOT / folder).rglob(files)):
            s = f.read_text()
            # Not what only tests say.
            s = s.split("#[cfg(test)]\nmod ")[0]
            for m in re.finditer(what, s):
                if f.name != "words.rs":
                    SAID.setdefault(folder, []).append([m[1]])
                    found.setdefault(m[1].replace("\\$", "$"), f.relative_to(ROOT).as_posix())
    return found


def extension(found):
    """A browser reads no .po files, so it has its own words as they are there."""
    here = [t for t, _ in found.items() if any(t in f for f in SAID["apps/browser-extension"])]
    all = {}
    for f in sorted((ROOT / "lang").glob("*.po")):
        old = read(f.read_text())
        all[f.stem] = {t: old[t] for t in here if old.get(t)}
    return json.dumps(all, ensure_ascii=False, indent=1) + "\n"


def read(po):
    all = {}
    for m in re.finditer(rf"^msgid {TEXT}\nmsgstr {TEXT}", po, re.M):
        all[m[1]] = m[2]
    return all


def main():
    check, found, missing = "--check" in sys.argv, collect(), 0
    for f in sorted((ROOT / "lang").glob("*.po")):
        old = read(f.read_text())
        old.pop("", None)
        out = f'msgid ""\nmsgstr ""\n"Content-Type: text/plain; charset=UTF-8\\n"\n"Language: {f.stem}\\n"\n'
        last = None
        for text, where in found.items():
            if where != last:
                out += f"\n#: {where}\n"
                last = where
            out += f'msgid "{text}"\nmsgstr "{old.get(text, "")}"\n\n'
        out = re.sub(r"\n{3,}", "\n\n", out).rstrip("\n") + "\n"
        none = [t for t in found if not old.get(t)]
        missing += len(none)
        print(f"{f.name}: {len(found) - len(none)} of {len(found)}")
        if check:
            for t in none:
                print(f"  missing: {t}")
        elif out != f.read_text():
            f.write_text(out)
    # It is made of the others, so it is only to be brought up to date.
    to, now = ROOT / "apps/browser-extension/words.json", extension(found)
    if not to.exists() or to.read_text() != now:
        if check:
            print("words.json of the browser extension is not up to date")
            missing += 1
        else:
            to.write_text(now)
    sys.exit(1 if check and missing else 0)


main()
