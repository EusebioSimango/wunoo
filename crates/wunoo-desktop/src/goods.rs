//! What somebody drags to another device.

use std::{fs::File, path::PathBuf, sync::Arc};

use wunoo_core::say;

/// Nobody means to send a longer text.
pub const MOST: usize = 4 << 20;

/// What is dragged.
#[derive(Debug, Clone, PartialEq)]
pub enum Goods {
    Files(Vec<PathBuf>),
    Page { url: String, title: String },
    Text(String),
    /// Something that becomes a file only when it is let go, such as a picture out of a page or
    /// what came with a mail.
    Promise,
    /// Then this is it.
    Made(Made),
}

/// A file that has no name on the disk, so nothing of it is left once it was sent.
#[derive(Debug, Clone)]
pub struct Made {
    pub name: String,
    pub file: Arc<File>,
}

impl PartialEq for Made {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.file, &other.file)
    }
}

/// If it is an address and nothing else, it is meant as one.
pub fn of_text(text: &str) -> Option<Goods> {
    let t = text.trim();
    if is_page(t) && !t.contains(char::is_whitespace) {
        return Some(Goods::Page { url: t.into(), title: String::new() });
    }
    (!t.is_empty() && text.len() <= MOST).then(|| Goods::Text(text.into()))
}

pub fn is_page(address: &str) -> bool {
    ["http://", "https://"].iter().any(|s| address.get(..s.len()).is_some_and(|b| b.eq_ignore_ascii_case(s)))
}

/// What a program calls it, but no place outside the folder, and nothing hidden.
pub fn name(said: &str) -> String {
    let own = said.rsplit(['/', '\\']).next().unwrap_or_default();
    let own: String = own.chars().filter(|c| !c.is_control()).collect();
    let own = own.trim().trim_start_matches('.');
    // The longest that any disk takes, with room for a number in front of the ending.
    let (stem, end) = own.rsplit_once('.').filter(|(s, e)| !s.is_empty() && e.len() < 12).unwrap_or((own, ""));
    let stem: String = stem.char_indices().take_while(|(i, c)| i + c.len_utf8() <= 200).map(|(_, c)| c).collect();
    match (stem.trim(), end) {
        ("", _) => say!("Picture"),
        (s, "") => s.into(),
        (s, e) => format!("{s}.{e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_a_page_only_if_it_is_nothing_else() {
        let page = |u: &str| Some(Goods::Page { url: u.into(), title: String::new() });
        assert_eq!(of_text(" https://a.b/c?d=1\n"), page("https://a.b/c?d=1"));
        assert_eq!(of_text("see https://a.b"), Some(Goods::Text("see https://a.b".into())));
        assert_eq!(of_text("https://a.b and more"), Some(Goods::Text("https://a.b and more".into())));
        assert_eq!(of_text(" x "), Some(Goods::Text(" x ".into())));
        assert_eq!(of_text(" \n"), None);
    }

    #[test]
    fn whatever_a_program_calls_it_stays_in_the_folder() {
        for (said, is) in [
            ("p.png", "p.png"),
            ("My trip; \u{e7}\u{e3}o.jpg", "My trip; \u{e7}\u{e3}o.jpg"),
            ("../../.bashrc", "bashrc"),
            ("/etc/passwd", "passwd"),
            ("C:\\x\\y.gif", "y.gif"),
            ("a\0b\n.png", "ab.png"),
            ("", "Picture"),
            ("..", "Picture"),
            ("a/", "Picture"),
            (".png", "png"),
        ] {
            assert_eq!(name(said), is, "{said:?}");
        }
        let long = name(&format!("{}.jpeg", "\u{e7}".repeat(300)));
        assert!(long.ends_with("\u{e7}.jpeg") && long.len() <= 205, "{}", long.len());
    }
}
