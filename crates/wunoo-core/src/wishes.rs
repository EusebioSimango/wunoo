//! One field for everything: somebody types a few letters, and this says what they may want, on
//! whichever device. Here, so that every app understands the same words. It only compares letters;
//! nothing that is typed leaves the device or is kept.

use crate::say;

/// Other words for the same, in English and in the language that is spoken. Whoever switched the language
/// may still have the old words in their fingers.
macro_rules! also {
    ($words:literal) => {
        format!("{} {}", $words, say!($words))
    };
}

/// What there is around, as the app knows it.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Around {
    pub devices: Vec<Near>,
    /// What plays, here and elsewhere.
    pub plays: Vec<Plays>,
    pub people: Vec<Person>,
    pub chats: Vec<Talk>,
    /// The device that makes calls and sends texts, if there is one.
    pub phone: Option<String>,
    pub in_call: bool,
    /// The others can be monitors of this one.
    pub adds_monitors: bool,
    /// What this one plays can be heard on others at the same moment, and whether it is.
    pub along: Option<bool>,
    /// The pages of the app itself.
    pub pages: Vec<Can>,
}

/// Another device that is within reach.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Near {
    pub id: String,
    pub name: String,
    pub camera: bool,
    /// What else can be done with it: id, name, and whether one is asked once more.
    pub can: Vec<Can>,
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Can {
    pub id: String,
    pub name: String,
    pub sign: String,
    pub sure: bool,
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Plays {
    /// Empty for this one.
    pub on: String,
    pub id: String,
    pub title: String,
    pub artist: String,
    pub app: String,
    pub playing: bool,
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Person {
    pub name: String,
    pub number: String,
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Talk {
    pub id: String,
    pub title: String,
    pub app: String,
}

/// `what` is a player, a number, a name, a text or a link, as each needs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum Does {
    ContinueThere,
    ContinueHere,
    /// On all devices at the same moment, or no longer if it is `off`.
    Everywhere,
    PlayPause,
    Next,
    Call,
    Text,
    HangUp,
    Chat,
    Ring,
    /// Something it said it can do.
    Do,
    SeeScreen,
    SeeCamera,
    ShowScreen,
    /// It becomes one more monitor.
    AddMonitor,
    SendFiles,
    Browse,
    Find,
    Copy,
    Open,
    /// A page of the app.
    Go,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Wish {
    pub does: Does,
    /// The device where it happens; empty for this one.
    pub on: String,
    pub what: String,
    pub title: String,
    /// What the picture beside it is called.
    pub sign: String,
    /// Nobody wants that by mistake, so ask once more.
    pub sure: bool,
}

const MOST: usize = 8;

/// The likeliest first. With nothing typed yet, what is at hand.
pub fn wishes(typed: &str, around: &Around) -> Vec<Wish> {
    let typed = typed.trim();
    let mut found = vec![];
    said(typed, around, &mut found);
    let words: Vec<String> = words(typed).filter(|w| !is_small(w)).collect();
    // Nobody is called because of a name that was typed in a hurry.
    let calls = words.iter().any(|w| ["call", "phone", "dial"].contains(&w.as_str()));
    for (mut wish, by_itself, other) in all(around) {
        wish.sure |= wish.does == Does::Call && !calls;
        let score = if typed.is_empty() { by_itself } else { fits(&words, &wish.title, &other).map_or(0, |s| s + by_itself * 3) };
        if score > 0 {
            found.push((score, wish));
        }
    }
    // What is equally likely stays in the order of the devices.
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    let mut out: Vec<Wish> = vec![];
    for (_, w) in found {
        if out.len() < MOST && !out.contains(&w) {
            out.push(w);
        }
    }
    out
}

/// What of it may be the name of somebody, to ask the phone for. Nothing if it is too little to go by.
pub fn name_in(typed: &str) -> Option<String> {
    let rest: Vec<&str> = typed
        .split_whitespace()
        .filter(|w| {
            let w = plain(w);
            !is_small(&w) && !is_one_of(&w, &also!("call phone dial text sms message write"))
        })
        .collect();
    let name = rest.join(" ");
    (link(typed).is_none() && rest.len() <= 3 && name.chars().count() >= 2).then_some(name)
}

/// They say nothing about what is meant.
fn is_small(word: &str) -> bool {
    is_one_of(word, &also!("on to the my in at of a an with from please"))
}

fn is_one_of(word: &str, all: &str) -> bool {
    all.split(' ').any(|w| plain(w) == word)
}

/// All that can be done without another word: how likely it is by itself, and what else it is called.
fn all(a: &Around) -> Vec<(Wish, u32, String)> {
    let mut all = vec![];
    let mut add = |does, on: &str, what: &str, title: String, sign: &str, by_itself: u32, other: String| {
        let wish = Wish { does, on: on.into(), what: what.into(), title, sign: sign.into(), sure: false };
        all.push((wish, by_itself, other));
    };
    if a.in_call {
        add(Does::HangUp, a.phone.as_deref().unwrap_or_default(), "", say!("Hang up"), "hangup", 9, also!("hang up end call stop"));
    }
    for p in &a.plays {
        let name = a.devices.iter().find(|d| d.id == p.on).map(|d| d.name.as_str());
        let about = format!("{} {} {}", p.title, p.artist, p.app);
        let title = short(if p.title.is_empty() { &p.app } else { &p.title }, 24);
        match name {
            None => {
                for d in &a.devices {
                    add(Does::ContinueThere, &d.id, &p.id, say!("Continue {} on {}", title, d.name), "play", 6, also!("continue move play") + &format!(" {about}"));
                }
                add(Does::PlayPause, "", &p.id, if p.playing { say!("Pause {}", title) } else { say!("Play {}", title) }, if p.playing { "pause" } else { "play" }, 3, also!("play pause stop resume here") + &format!(" {about}"));
                add(Does::Next, "", &p.id, say!("Next"), "next", 0, also!("next skip here") + &format!(" {about}"));
            }
            Some(name) => {
                add(Does::ContinueHere, "", &format!("{} {}", p.on, p.id), say!("Continue {} here", title), "play", 7, also!("continue move play") + &format!(" {name} {about}"));
                add(Does::PlayPause, &p.on, &p.id, if p.playing { say!("Pause {} on {}", title, name) } else { say!("Play {} on {}", title, name) }, if p.playing { "pause" } else { "play" }, 3, also!("play pause stop resume") + &format!(" {about}"));
                add(Does::Next, &p.on, &p.id, say!("Next on {}", name), "next", 0, also!("next skip") + &format!(" {about}"));
            }
        }
    }
    let here = a.plays.iter().any(|p| p.on.is_empty() && p.playing);
    match a.along {
        Some(true) => add(Does::Everywhere, "", "off", say!("Play it only here"), "everywhere", 6, also!("only here stop everywhere all devices speakers")),
        Some(false) => add(Does::Everywhere, "", "", say!("Play it on all devices"), "everywhere", if here { 5 } else { 0 }, also!("play everywhere all devices speakers rooms house party together")),
        None => {}
    }
    for c in &a.chats {
        add(Does::Chat, "", &c.id, say!("Write to {}", c.title), "message", 1, also!("write message chat answer reply open") + " " + &c.app);
    }
    if let Some(phone) = &a.phone {
        for p in &a.people {
            add(Does::Call, phone, &p.number, say!("Call {}", p.name), "call", 1, also!("call phone ring") + " " + &p.number);
            add(Does::Text, phone, &p.number, say!("Text {}", p.name), "message", 0, also!("text message sms write") + " " + &p.number);
        }
    }
    for d in &a.devices {
        let n = &d.name;
        add(Does::SendFiles, &d.id, "", say!("Send files to {}", n), "up", 2, also!("send files share give photo video document"));
        add(Does::Ring, &d.id, "", say!("Ring {}", n), "bell", 2, also!("ring find lost where sound"));
        add(Does::SeeScreen, &d.id, "", say!("See the screen of {}", n), "see", 2, also!("see screen mirror look watch control use"));
        if d.camera {
            add(Does::SeeCamera, &d.id, "", say!("See through the camera of {}", n), "camera", 0, also!("see camera look webcam watch"));
        }
        add(Does::ShowScreen, &d.id, "", say!("Show this screen on {}", n), "show", 0, also!("show screen share mirror cast present project"));
        if a.adds_monitors {
            add(Does::AddMonitor, &d.id, "", say!("Use {} as second monitor", n), "monitor", 0, also!("second monitor screen display extend add bigger"));
        }
        add(Does::Browse, &d.id, "", say!("Look through the files on {}", n), "files", 1, also!("look through files browse folder open photos documents"));
    }
    drop(add);
    for d in &a.devices {
        for c in &d.can {
            let other = match c.id.as_str() {
                "lock" => also!("lock secure close"),
                "sleep" => also!("sleep suspend standby"),
                "off" => also!("turn off shut down shutdown power"),
                _ => also!("open start launch"),
            };
            let title = match c.id.as_str() {
                "lock" | "unlock" | "off" => format!("{} {}", c.name, d.name),
                "sleep" => say!("Put {} to sleep", d.name),
                id if id.starts_with("start:") => say!("Open {} on {}", c.name, d.name),
                _ => say!("{} on {}", c.name, d.name),
            };
            let wish = Wish {
                does: Does::Do, on: d.id.clone(), what: c.id.clone(), title,
                sign: c.sign.clone(), sure: c.sure,
            };
            // Those that ask once more are only for whoever looks for them.
            all.push((wish, if c.sure { 0 } else { 1 }, other));
        }
    }
    for p in &a.pages {
        let wish = Wish { does: Does::Go, on: String::new(), what: p.id.clone(), title: p.name.clone(), sign: p.sign.clone(), sure: false };
        all.push((wish, 0, also!("open show page go")));
    }
    all
}

/// What needs more than a name: a link, a number, a text to copy, something to look for.
fn said(typed: &str, a: &Around, found: &mut Vec<(u32, Wish)>) {
    let mut add = |score, does, on: &str, what: &str, title: String, sign: &str| {
        found.push((score, Wish { does, on: on.into(), what: what.into(), title, sign: sign.into(), sure: false }));
    };
    if let Some(link) = link(typed) {
        for d in &a.devices {
            add(990, Does::Open, &d.id, &link, say!("Open it on {}", d.name), "web");
            add(980, Does::Copy, &d.id, typed, say!("Copy it to {}", d.name), "text");
        }
        return;
    }
    if let (Some(n), Some(phone)) = (number(typed), &a.phone) {
        // Somebody in the list may have it, and has a name.
        if !a.people.iter().any(|p| number(&p.number).as_ref() == Some(&n)) {
            add(400, Does::Call, phone, &n, say!("Call {}", n), "call");
            add(399, Does::Text, phone, &n, say!("Text {}", n), "message");
        }
    }
    let Some((verb, rest)) = typed.split_once(char::is_whitespace) else { return };
    let verb = plain(verb);
    let does = if is_one_of(&verb, &also!("copy")) {
        Does::Copy
    } else if is_one_of(&verb, &also!("find search look")) {
        Does::Find
    } else {
        return;
    };
    // "to Ana's phone" at the end says where, if there is such a device.
    let (rest, only) = place(rest.trim(), a);
    if rest.is_empty() {
        return;
    }
    // Who looks for something need not know where it is.
    if matches!(does, Does::Find) && only.is_none() && !a.devices.is_empty() {
        add(40, does, "", rest, say!("Find “{}” on all your devices", short(rest, 24)), "files");
    }
    for d in a.devices.iter().filter(|d| only.is_none_or(|o| o == d.id)) {
        match does {
            Does::Copy => add(900, does, &d.id, rest, say!("Copy “{}” to {}", short(rest, 24), d.name), "text"),
            _ => add(30, does, &d.id, rest, say!("Find “{}” on {}", short(rest, 24), d.name), "files"),
        }
    }
}

/// Takes "on Desk" or "to Desk" off the end, if one device is meant by it.
fn place<'a>(text: &'a str, a: &'a Around) -> (&'a str, Option<&'a str>) {
    // As they are said between a thing and a device.
    for by in also!("to on in").split(' ') {
        let by = &format!(" {by} ");
        let Some(at) = text.rfind(by.as_str()) else { continue };
        let name: Vec<String> = words(&text[at + by.len()..]).filter(|w| !is_small(w)).collect();
        let mut meant = a.devices.iter().filter(|d| !name.is_empty() && fits(&name, &d.name, "").is_some());
        if let (Some(d), None) = (meant.next(), meant.next()) {
            return (text[..at].trim(), Some(&d.id));
        }
    }
    (text, None)
}

/// How well it fits, if every word that was typed is in there: as a whole, as its beginning, or
/// nearly so.
fn fits(typed: &[String], title: &str, other: &str) -> Option<u32> {
    if typed.is_empty() {
        return None;
    }
    let (title, other): (Vec<String>, Vec<String>) = (words(title).collect(), words(other).collect());
    let one = |w: &String| {
        let best = |of: &[String], whole, begins, nearly| {
            of.iter().filter_map(|o| {
                if o == w { Some(whole) } else if o.starts_with(w.as_str()) { Some(begins) } else if near(w, o) { Some(nearly) } else { None }
            }).max()
        };
        best(&title, 9, 6, 2).max(best(&other, 5, 3, 1))
    };
    let mut sum = 0;
    for w in typed {
        sum += one(w)?;
    }
    // The first word is mostly the verb.
    if title.first().is_some_and(|t| t.starts_with(&typed[0])) {
        sum += 3;
    }
    // Of two that fit, the one that says less more than that.
    Some(sum * 40 / typed.len() as u32 + 8u32.saturating_sub(title.len() as u32))
}

/// One letter too many, too few, wrong, or two that changed places.
fn near(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len() < 4 || a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[start..], &b[start..]);
    match (a, b) {
        ([x, y, a @ ..], [v, w, b @ ..]) if x == w && y == v && a == b => true,
        _ => a.get(1..) == b.get(1..) || a.get(1..) == Some(b) || Some(a) == b.get(1..),
    }
}

fn words(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split(|c: char| !c.is_alphanumeric() && c != '\'' && c != '’').map(|w| plain(w).replace("'s", "").replace(['\'', '’'], "")).filter(|w| !w.is_empty())
}

/// Small letters without accents, as people type them in a hurry.
fn plain(s: &str) -> String {
    s.chars().flat_map(char::to_lowercase).map(|c| match c {
        'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'ø' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        '’' => '\'',
        c => c,
    }).collect()
}

fn link(s: &str) -> Option<String> {
    if s.contains(char::is_whitespace) {
        return None;
    }
    let full = if s.starts_with("www.") { format!("https://{s}") } else { s.to_owned() };
    crate::handoff::is_safe_to_open(&full).then_some(full)
}

/// A telephone number, if it is nothing else.
fn number(s: &str) -> Option<String> {
    let s = s.trim();
    let plain: String = s.chars().filter(|c| !matches!(c, ' ' | '-' | '(' | ')' | '.' | '/')).collect();
    let digits = plain.strip_prefix('+').unwrap_or(&plain);
    ((3..=15).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit())).then_some(plain)
}

/// So that what follows can still be read in a narrow window.
fn short(s: &str, most: usize) -> String {
    if s.chars().count() <= most { return s.into() }
    let begins: String = s.chars().take(most - 1).collect();
    format!("{}…", begins.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn around() -> Around {
        let can = |id: &str, name: &str, sure| Can { id: id.into(), name: name.into(), sign: id.into(), sure };
        let near = |id: &str, name: &str, camera, can| Near { id: id.into(), name: name.into(), camera, can };
        let person = |name: &str, number: &str| Person { name: name.into(), number: number.into() };
        let plays = |on: &str, id: &str, title: &str, app: &str| Plays { on: on.into(), id: id.into(), title: title.into(), app: app.into(), playing: true, ..Default::default() };
        Around {
            devices: vec![
                near("p", "Ana's phone", true, vec![can("light", "Light", false)]),
                near("w", "Work laptop", false, vec![can("lock", "Lock", false), can("off", "Turn off", true), can("start:x", "Blender", false)]),
            ],
            plays: vec![plays("", "s", "Slow tide", "Spotify"), plays("p", "v", "How a lighthouse lens is made", "YouTube")],
            people: vec![person("Inês Lopes", "+351 555 0102"), person("Bruno Costa", "+351 555 0101")],
            chats: vec![Talk { id: "c".into(), title: "Rui".into(), app: "WhatsApp".into() }],
            phone: Some("p".into()),
            in_call: false,
            adds_monitors: true,
            along: Some(false),
            pages: vec![can("settings", "Settings", false)],
        }
    }

    /// What comes first, and where.
    fn first(typed: &str) -> (Does, String, String) {
        let w = wishes(typed, &around()).into_iter().next().unwrap_or_else(|| panic!("nothing for {typed:?}"));
        (w.does, w.on, w.what)
    }
    fn is(typed: &str, does: Does, on: &str, what: &str) {
        assert_eq!(first(typed), (does, on.into(), what.into()), "{typed}: {:#?}", wishes(typed, &around()));
    }

    #[test]
    fn a_few_letters_are_enough() {
        is("everywhere", Does::Everywhere, "", "");
        is("play everywhere", Does::Everywhere, "", "");
        is("ring", Does::Ring, "p", "");
        is("ring work", Does::Ring, "w", "");
        is("lock", Does::Do, "w", "lock");
        is("second monitor", Does::AddMonitor, "p", "");
        is("lock the laptop", Does::Do, "w", "lock");
        is("bl", Does::Do, "w", "start:x");
        is("ines", Does::Call, "p", "+351 555 0102");
        is("text ines", Does::Text, "p", "+351 555 0102");
        is("rui", Does::Chat, "", "c");
        is("camera", Does::SeeCamera, "p", "");
        is("continue here", Does::ContinueHere, "", "p v");
        is("slow", Does::ContinueThere, "p", "s");
        is("slow laptop", Does::ContinueThere, "w", "s");
        is("pause youtube", Does::PlayPause, "p", "v");
        is("files ana", Does::SendFiles, "p", "");
        is("light", Does::Do, "p", "light");
        is("sett", Does::Go, "", "settings");
    }

    #[test]
    fn nobody_is_called_by_mistake() {
        assert!(wishes("ines", &around())[0].sure);
        assert!(!wishes("call ines", &around())[0].sure);
        assert_eq!(name_in("call Inês Lopes").as_deref(), Some("Inês Lopes"));
        assert_eq!(name_in("text to b"), None);
        assert_eq!(name_in("https://example.org"), None);
    }

    #[test]
    fn a_wrong_letter_does_no_harm() {
        is("contniue here", Does::ContinueHere, "", "p v");
        is("bruni", Does::Call, "p", "+351 555 0101");
        is("lock latop", Does::Do, "w", "lock");
    }

    #[test]
    fn what_was_typed_goes_along() {
        is("https://example.org/a?b=1", Does::Open, "p", "https://example.org/a?b=1");
        is("www.example.org", Does::Open, "p", "https://www.example.org");
        is("copy See you at 9 to work laptop", Does::Copy, "w", "See you at 9");
        is("copy a letter to Rui", Does::Copy, "p", "a letter to Rui");
        is("find invoice on ana", Does::Find, "p", "invoice");
        // Nobody has to say where it is.
        is("find invoice", Does::Find, "", "invoice");
        is("+258 84 555 0199", Does::Call, "p", "+258845550199");
        // Known, so by its name.
        assert_eq!(wishes("+351 555 0102", &around())[0].title, "Call Inês Lopes");
    }

    #[test]
    fn nothing_dangerous_comes_by_itself() {
        let w = wishes("", &around());
        assert!(!w.is_empty() && w.len() <= MOST && w.iter().all(|w| !w.sure), "{w:#?}");
        assert_eq!(w[0].does, Does::ContinueHere);
        let off = wishes("turn off", &around());
        assert!(off[0].sure && off[0].what == "off");
        // Not everything that can be typed can be opened.
        assert!(wishes("file:///etc/passwd", &around()).iter().all(|w| w.does != Does::Open));
        assert_eq!(wishes("zzzzqq", &around()), []);
        assert_eq!(wishes("ring", &Around::default()), []);
    }
}
