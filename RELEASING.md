# A release

1. Once, and only by whoever holds the keys: `scripts/android-key.sh FILE` makes the key that the app for Android is
   signed with from then on. Before that, no version of it can be put over another.
2. Wait until all has been built for the commit. Two of the workflows run only when something of theirs has changed:
   start *iOS* and *HarmonyOS* by hand if they are to be part of it. `scripts/release.py --try COMMIT DIR` gets
   everything and shows what the page will say.
3. `git tag v0.2.0 COMMIT && git push origin v0.2.0`. A draft with all files and their sums comes under *Releases*.
4. Read it, try a file or two of it, and publish it.
