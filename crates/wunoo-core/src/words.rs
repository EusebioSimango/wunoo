//! What people read, in their own language. The words stand in `lang/`, one file for each language, the
//! same for all apps. In the code they are English, and that is what stays where a language has no
//! word for something yet.

use std::{
    collections::HashMap,
    fmt::Display,
    sync::{LazyLock, RwLock},
};

type Words = HashMap<String, String>;

/// By the name that a language has for itself, so that whoever looks for theirs can read it.
const LANGUAGES: [(&str, &str, &str); 3] = [
    ("es", "Español", include_str!("../../../lang/es.po")),
    ("fr", "Français", include_str!("../../../lang/fr.po")),
    ("pt", "Português", include_str!("../../../lang/pt.po")),
];

static NOW: LazyLock<RwLock<(&'static str, Words)>> = LazyLock::new(|| RwLock::new(("en", Words::new())));

/// Their short names, and what they are called.
pub fn languages() -> Vec<(&'static str, &'static str)> {
    [("en", "English")].into_iter().chain(LANGUAGES.map(|l| (l.0, l.1))).collect()
}

/// What of that there is for somebody who speaks `locale`, such as "pt-MZ" or "pt_BR.UTF-8".
pub fn nearest(locale: &str) -> &'static str {
    let short = locale.split(['-', '_', '.', '@']).next().unwrap_or_default().to_lowercase();
    LANGUAGES.iter().find(|l| l.0 == short).map_or("en", |l| l.0)
}

/// From now on everything is said in that language. Says which one it is.
pub fn speak(locale: &str) -> &'static str {
    let to = nearest(locale);
    *NOW.write().unwrap() = (to, words(to));
    to
}

pub fn spoken() -> &'static str {
    NOW.read().unwrap().0
}

/// All that there is in a language, by what it is in English.
pub fn words(language: &str) -> HashMap<String, String> {
    LANGUAGES.iter().find(|l| l.0 == language).map(|l| read(l.2)).unwrap_or_default()
}

/// See [`fill`], in another language than that of this device: these are its [`words`].
pub fn fill_from(of: &HashMap<String, String>, english: &str, with: &[&dyn Display]) -> String {
    fill_in(of.get(english).map_or(english, String::as_str), with)
}

/// See [`say!`](crate::say).
pub fn fill(english: &str, with: &[&dyn Display]) -> String {
    let now = NOW.read().unwrap();
    fill_in(now.1.get(english).map_or(english, String::as_str), with)
}

/// Puts one after the other in the place of `{}`, or where `{0}`, `{1}` and so on stand: other languages have
/// another order.
fn fill_in(text: &str, with: &[&dyn Display]) -> String {
    let (mut all, mut rest, mut next) = (String::new(), text, 0);
    while let Some((before, after)) = rest.split_once('{') {
        all += &before.replace("}}", "}");
        rest = after;
        if let Some(r) = after.strip_prefix('{') {
            all.push('{');
            rest = r;
            continue;
        }
        let Some((which, r)) = after.split_once('}') else { break };
        let i = which.parse().unwrap_or(next);
        next = i + 1;
        if let Some(w) = with.get(i) {
            all += &w.to_string();
        }
        rest = r;
    }
    all + &rest.replace("}}", "}")
}

/// Text for people, as `format!` makes it, in the language they speak. What is put into it stands
/// after it, never within the braces.
#[macro_export]
macro_rules! say {
    ($text:literal $(, $with:expr)* $(,)?) => {{
        // Only so that the compiler counts them.
        let _ = || ::std::format!($text $(, $with)*);
        $crate::words::fill($text, &[$(&$with as &dyn ::std::fmt::Display),*])
    }};
}

/// The files are those that translators know: `msgid "English"`, then `msgstr "the same in that language"`.
fn read(po: &str) -> Words {
    let mut all = Words::new();
    let (mut id, mut says, mut in_id) = (String::new(), String::new(), true);
    // One more, for the last of them.
    for l in po.lines().chain(["msgid \"\""]) {
        let l = l.trim();
        let more = if let Some(l) = l.strip_prefix("msgid ") {
            let (i, s) = (std::mem::take(&mut id), std::mem::take(&mut says));
            if !i.is_empty() && !s.is_empty() {
                all.insert(i, s);
            }
            in_id = true;
            l
        } else if let Some(l) = l.strip_prefix("msgstr ") {
            in_id = false;
            l
        } else if l.starts_with('"') {
            l
        } else {
            continue;
        };
        let more = more.trim().trim_start_matches('"').strip_suffix('"').unwrap_or_default();
        let to = if in_id { &mut id } else { &mut says };
        let mut c = more.chars();
        while let Some(x) = c.next() {
            to.push(match x {
                '\\' => match c.next() {
                    Some('n') => '\n',
                    Some('t') => '\t',
                    Some(x) => x,
                    None => break,
                },
                x => x,
            });
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_read() {
        let w = read("msgid \"\"\nmsgstr \"Language: pt\\n\"\n\n# in a list\nmsgid \"Say \\\"yes\\\"\\n\"\n\"now\"\nmsgstr \"Diga \"\n\"sim\"\n\nmsgid \"New\"\nmsgstr \"\"\n");
        assert_eq!(w, HashMap::from([("Say \"yes\"\nnow".to_string(), "Diga sim".to_string())]));
    }

    #[test]
    fn what_is_put_in_may_have_another_place() {
        assert_eq!(fill_in("{} on {}", &[&"A song", &"Ana"]), "A song on Ana");
        assert_eq!(fill_in("{1}: {0} {{}}", &[&"A song", &"Ana"]), "Ana: A song {}");
        assert_eq!(fill_in("{} {}", &[&1]), "1 ");
    }

    #[test]
    fn whoever_speaks_none_of_them_reads_english() {
        assert_eq!((nearest("pt_MZ.UTF-8"), nearest("FR"), nearest("sw-KE"), nearest("")), ("pt", "fr", "en", "en"));
        assert_eq!(say!("{} of {}", 1, "2"), "1 of 2");
    }

    /// Nothing is missing, and what is put in is not forgotten.
    #[test]
    fn all_that_is_translated_fits() {
        let marks = |s: &str| {
            let mut all: Vec<usize> = vec![];
            for (i, p) in s.split('{').skip(1).enumerate() {
                all.push(p.split('}').next().unwrap().parse().unwrap_or(i));
            }
            all.sort_unstable();
            all
        };
        for (short, _, file) in LANGUAGES {
            for (id, says) in read(file) {
                // "This phone" or "this tablet" is one word less where both are of another gender.
                let (from, to) = (marks(&id), marks(&says));
                let less = id.to_lowercase().contains("this {}") && to.len() + 1 == from.len() && to.iter().all(|i| from.contains(i));
                assert!(from == to || less, "{short}: {id}");
                assert_eq!(id.ends_with('.'), says.ends_with('.'), "{short}: {id}");
            }
        }
    }
}
