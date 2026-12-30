#!/usr/bin/env python3
"""Puts what was built and tried of one commit on one page, as a draft that a person has to publish.

    scripts/release.py v0.2.0              the commit of that tag; the draft is made on GitHub
    scripts/release.py --try COMMIT DIR    only gets everything into DIR, and says what the page would say

Nothing is built again: what is released is what was tried. Needs `gh`, with a right to write for a draft.
"""
import hashlib
import json
import pathlib
import shutil
import subprocess
import sys

REPO = "Tnsor-Labs/wunoo"
# Workflow, job, what it keeps, the file in it, its name on the page, for whom, and what one has to know.
ALL = [
    ("Build", "Windows", "wunoo-windows-setup", "*.exe", "Wunoo-{v}-windows.exe", "Windows 10 and 11",
     "Nobody has signed it yet, so Windows warns: \"More info\", then \"Run anyway\"."),
    ("Build", "Windows on ARM", "wunoo-windows-arm-setup", "*.exe", "Wunoo-{v}-windows-arm.exe", "Windows 11 on ARM",
     "Windows warns here, too: \"More info\", then \"Run anyway\"."),
    ("Build", "Android", "wunoo-android-apk", "*.apk", "Wunoo-{v}-android.apk", "Android 11 and later", "Android asks whether it may install apps from there."),
    ("Build", "Linux, package", "wunoo-linux-deb", "*.deb", "wunoo_{v}_amd64.deb", "Debian, Ubuntu, Mint", "`sudo apt install ./wunoo_{v}_amd64.deb`"),
    ("Build", "Linux, package", "wunoo-linux-rpm", "*.rpm", "wunoo-{v}.x86_64.rpm", "Fedora, openSUSE", "`sudo dnf install ./wunoo-{v}.x86_64.rpm`, or with `zypper`."),
    ("Apple", "Mac", "wunoo-mac", "*.dmg", "Wunoo-{v}-mac.dmg", "Mac with a chip from Apple, macOS 13 and later",
     "macOS refuses it the first time: System Settings, Privacy & Security, \"Open Anyway\"."),
    ("Apple", "Mac with Intel", "wunoo-mac-intel", "*.dmg", "Wunoo-{v}-mac-intel.dmg", "Mac with Intel, macOS 13 and later",
     "macOS refuses it the first time: System Settings, Privacy & Security, \"Open Anyway\"."),
    ("Build", "Browser extension", "wunoo-browser-extension", None, "Wunoo-{v}-browser.zip", "Chrome, Edge, Brave", "Unpack it, then \"Load unpacked\" in the extensions of the browser. Optional."),
    ("iOS", "For real ones", "wunoo-ios", "*.ipa", "Wunoo-{v}-ios-unsigned.ipa", "iPhone and iPad, iOS 16 and later", "For those who sign apps themselves."),
    ("HarmonyOS", None, "wunoo-harmony", "*.hap", "Wunoo-{v}-harmony-unsigned.hap", "HarmonyOS", "For those who sign apps themselves."),
]
# Without these there is no release.
NEEDED = {"wunoo-windows-setup", "wunoo-android-apk", "wunoo-linux-deb"}


def gh(*args):
    return subprocess.run(["gh", *args], check=True, stdout=subprocess.PIPE, text=True).stdout


def green(commit):
    """The jobs that went well, by workflow and name, with the run they belong to. The newest counts."""
    found = {}
    runs = json.loads(gh("run", "list", "-R", REPO, "-c", commit, "-L", "50", "--json", "databaseId,workflowName"))
    for r in sorted(runs, key=lambda r: r["databaseId"]):
        for j in json.loads(gh("run", "view", str(r["databaseId"]), "-R", REPO, "--json", "jobs"))["jobs"]:
            if j["conclusion"] == "success":
                found[r["workflowName"], j["name"]] = found[r["workflowName"], None] = r["databaseId"]
    return found


def main():
    dry = sys.argv[1] == "--try"
    tag = "v0.0.0" if dry else sys.argv[1]
    version = tag.removeprefix("v")
    commit = subprocess.run(["git", "rev-parse", (sys.argv[2] if dry else tag) + "^{commit}"], check=True, stdout=subprocess.PIPE, text=True).stdout.strip()
    to = pathlib.Path(sys.argv[3] if dry else "target/release-page")
    to.mkdir(parents=True, exist_ok=True)
    if any(to.iterdir()):
        sys.exit(f"there is something in {to} already")
    jobs = green(commit)
    rows, missing = [], []
    for workflow, job, artifact, pattern, name, who, how in ALL:
        run = jobs.get((workflow, job))
        if run is None:
            if artifact in NEEDED:
                sys.exit(f"\"{job}\" of {workflow} has not gone well for {commit[:7]}, so there is nothing to release")
            missing.append(who)
            continue
        name, how = name.format(v=version), how.format(v=version)
        got = to / ".got" / artifact
        gh("run", "download", str(run), "-R", REPO, "-n", artifact, "-D", str(got))
        if pattern is None:
            subprocess.run(["zip", "-qr", str((to / name).resolve()), "."], check=True, cwd=got)
        else:
            files = sorted(got.rglob(pattern))
            if len(files) != 1:
                sys.exit(f"{artifact} has {len(files)} files like {pattern}, and not one")
            files[0].rename(to / name)
        if name.endswith(".apk") and b"Android Debug" in (to / name).read_bytes():
            how += " It is one to try out: the next version cannot be put over it, only in its place."
        rows.append((who, name, how))
        print(f"{name}: {(to / name).stat().st_size / 1e6:.1f} MB")
    shutil.rmtree(to / ".got")
    sums = "".join(f"{hashlib.sha256((to / n).read_bytes()).hexdigest()}  {n}\n" for _, n, _ in rows)
    (to / "SHA256SUMS").write_text(sums)
    text = ["All your devices, working as one: install it on two of them, and pair them once. No account, and no server.", "",
            "| For | File | |", "|---|---|---|", *(f"| {who} | `{name}` | {how} |" for who, name, how in rows), ""]
    if missing:
        text += [f"Not there this time: {', '.join(missing)}.", ""]
    text += [f"Built and tried by GitHub from {commit}. What works where is in the [README](https://github.com/{REPO}/blob/{commit}/README.md#status)."]
    text = "\n".join(text)
    if dry:
        return print("\n" + text)
    note = to.with_suffix(".md")
    note.write_text(text)
    gh("release", "create", tag, "-R", REPO, "--draft", "--prerelease", "--verify-tag", "--title", f"Wunoo {version}", "--notes-file", str(note), *(str(f) for f in sorted(to.iterdir())))
    print(f"The draft of {tag} is there. It is seen by all once somebody publishes it.")


main()
