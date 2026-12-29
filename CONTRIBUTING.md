# Contributing

Reports of what does not work, ideas and changes are welcome. For something larger, open an
issue first, so that nobody works for nothing. For a weakness, see [SECURITY.md](SECURITY.md).

Before a pull request, run `cargo test`. GitHub builds and tests it for the other systems.

## Another language

All that people read stands in [lang](lang), one file for each language. Copy `lang/es.po` to the
short name of yours, such as `lang/sw.po`, and write what stands after each `msgid` in your language after
the `msgstr` below it. Any editor for `.po` files does that, or a plain one. `{}` stands for a name or
a number and has to stay. What is left empty stays English, so half of it helps, too.

Then name it in `LANGUAGES` in `crates/wunoo-core/src/words.rs`, and for Android in
`res/xml/languages.xml`, where a small `res/values-…/strings.xml` has the few words that Android shows itself. `scripts/words.py` says what is missing,
and brings the files up to date when a text in the code is new or other. To look at it:

    WUNOO_LANG=sw cargo run -p wunoo-desktop --bin wunoo -- gallery pages

A line of words without capitals is what "Just type" also understands for something: put there what
people may type for it, as many as you like.

## Whose it is

Wunoo is under the [GPL, version 3](LICENSE), and its owner, Tnsor Labs, Lda, may also give other licences for it,
such as to a company that wants a closed version. For that to stay possible, with a contribution
you say that:

- it is your own work, or you may pass it on in this way,
- it may be used under the GPL, version 3,
- Tnsor Labs, Lda may also pass it on under other licences, for money too.

You keep your own rights to it. Please write "I agree to CONTRIBUTING.md" in your pull request.

## A release

1. Once, and only by whoever holds the keys: `scripts/android-key.sh FILE` makes the key that the app for Android is
   signed with from then on. Before that, no version of it can be put over another.
2. Wait until all has been built for the commit. Two of the workflows run only when something of theirs has changed:
   start *iOS* and *HarmonyOS* by hand if they are to be part of it. `scripts/release.py --try COMMIT DIR` gets
   everything and shows what the page will say.
3. `git tag v0.2.0 COMMIT && git push origin v0.2.0`. A draft with all files and their sums comes under *Releases*.
4. Read it, try a file or two of it, and publish it.
