//! The programs of this computer, as its menu has them. Other devices may start those that the
//! user chose for them.

use std::{
    collections::{HashMap, HashSet},
    env,
    ffi::OsStr,
    fs, io,
    os::unix::{ffi::OsStrExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use image::{RgbaImage, codecs::png::{CompressionType, FilterType, PngEncoder}};
use parking_lot::RwLock;
use resvg::{tiny_skia, usvg};
use zbus::{Connection, Proxy, zvariant::OwnedValue};
use wunoo_core::say;

use super::driver;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Program {
    /// The name of its entry in the menu, such as `org.gnome.Calculator.desktop`.
    pub id: String,
    pub name: String,
    /// The name of its picture, or the file.
    icon: String,
    run: Vec<String>,
    within: Option<PathBuf>,
}

/// How large the pictures are that other devices get.
const PICTURE: u32 = 64;

const OPENS: Duration = Duration::from_millis(250);

/// The set of pictures this desktop uses.
static THEME: RwLock<String> = RwLock::new(String::new());

/// Asks which one that is. Without an answer, programs have the pictures they came with.
pub async fn learn_theme() -> Result<()> {
    let bus = Connection::session().await?;
    let portal = Proxy::new(&bus, "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.portal.Settings").await?;
    let v: OwnedValue = portal.call("Read", &("org.gnome.desktop.interface", "icon-theme")).await?;
    let v = v.downcast_ref::<zbus::zvariant::Value>().ok().and_then(|v| v.try_to_owned().ok()).unwrap_or(v);
    *THEME.write() = <&str>::try_from(&v)?.into();
    Ok(())
}

/// Where programs and their pictures are. What the user has comes before what the system has.
fn places() -> Vec<PathBuf> {
    let system = env::var("XDG_DATA_DIRS").ok().filter(|v| !v.is_empty()).unwrap_or("/usr/local/share:/usr/share".into());
    let more = ["/var/lib/flatpak/exports/share", "/var/lib/snapd/desktop"];
    let mut seen = HashSet::new();
    let all = dirs::data_dir().into_iter().chain(system.split(':').chain(more).map(|d| PathBuf::from(d.trim_end_matches('/'))));
    all.filter(|d| seen.insert(d.clone())).collect()
}

/// All that the menu shows, by name.
pub fn all() -> Vec<Program> {
    let wanted = Wanted::here();
    let (mut seen, mut all) = (HashSet::new(), vec![]);
    for top in places().iter().map(|p| p.join("applications")) {
        let mut look = vec![(top.clone(), 0)];
        while let Some((dir, deep)) = look.pop() {
            for f in fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
                if f.is_dir() {
                    if deep < 3 {
                        look.push((f, deep + 1));
                    }
                    continue;
                }
                let Some(id) = f.strip_prefix(&top).ok().and_then(Path::to_str).map(|n| n.replace('/', "-")) else { continue };
                // The first one counts, even if it only says that it is not to be shown.
                if id.ends_with(".desktop") && id != "wunoo.desktop" && seen.insert(id.clone()) {
                    all.extend(fs::read_to_string(&f).ok().and_then(|text| read(&id, &text, &wanted)));
                }
            }
        }
    }
    all.sort_by_key(|p: &Program| (p.name.to_lowercase(), p.id.clone()));
    all
}

pub fn find(id: &str) -> Option<Program> {
    all().into_iter().find(|p| p.id == id)
}

/// What belongs into the menu of this user.
struct Wanted {
    tongues: Vec<String>,
    desktops: Vec<String>,
}

impl Wanted {
    fn here() -> Self {
        let set = |k: &str| env::var(k).ok().filter(|v| !v.is_empty());
        let tongue = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|k| set(k)).unwrap_or_default();
        let tongue = tongue.split(['.', '@']).next().unwrap_or_default().to_string();
        let short = tongue.split('_').next().unwrap_or_default().to_string();
        let desktops = set("XDG_CURRENT_DESKTOP").unwrap_or_default().split(':').map(str::to_string).collect();
        Self { tongues: vec![tongue, short], desktops }
    }
}

/// One entry of the menu, if it belongs there and is a program with a window.
fn read(id: &str, text: &str, wanted: &Wanted) -> Option<Program> {
    let lines = text.lines().skip_while(|l| l.trim() != "[Desktop Entry]").skip(1).take_while(|l| !l.starts_with('['));
    let e: HashMap<&str, &str> = lines.filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim(), v.trim())).collect();
    let is = |k: &str| e.get(k).is_some_and(|v| *v == "true");
    let among = |k: &str| e.get(k).map(|v| v.split(';').any(|d| wanted.desktops.iter().any(|w| w == d)));
    let there = e.get("TryExec").is_none_or(|t| on_path(t));
    if e.get("Type") != Some(&"Application") || is("NoDisplay") || is("Hidden") || is("Terminal") || !there
        || among("OnlyShowIn") == Some(false) || among("NotShowIn") == Some(true)
    {
        return None;
    }
    let name = wanted.tongues.iter().find_map(|t| e.get(format!("Name[{t}]").as_str())).or(e.get("Name"))?;
    let (name, icon) = (plain(name), plain(e.get("Icon").unwrap_or(&"")));
    let run = words(&plain(e.get("Exec")?))?.into_iter().filter_map(|w| match w.as_str() {
        "%c" => Some(name.clone()),
        // Files and links, of which there are none, and things nobody uses any more.
        "%f" | "%F" | "%u" | "%U" | "%i" | "%k" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => None,
        _ => Some(w.replace("%%", "%")),
    });
    let run: Vec<String> = run.collect();
    (!run.is_empty()).then(|| Program { id: id.into(), name, icon, run, within: e.get("Path").filter(|p| !p.is_empty()).map(PathBuf::from) })
}

fn on_path(program: &str) -> bool {
    env::split_paths(&env::var_os("PATH").unwrap_or_default()).any(|d| d.join(program).is_file())
}

/// Without the signs that stand for spaces and ends of lines.
fn plain(value: &str) -> String {
    let (mut out, mut chars) = (String::new(), value.chars());
    while let Some(c) = chars.next() {
        match (c, if c == '\\' { chars.next() } else { None }) {
            ('\\', Some('s')) => out.push(' '),
            ('\\', Some('n')) => out.push('\n'),
            ('\\', Some('t')) => out.push('\t'),
            ('\\', Some('r')) => out.push('\r'),
            ('\\', Some('\\')) => out.push('\\'),
            ('\\', Some(o)) => out.extend(['\\', o]),
            _ => out.push(c),
        }
    }
    out
}

/// What is to be run, word by word. A word in quotes may have spaces in it.
fn words(line: &str) -> Option<Vec<String>> {
    let (mut all, mut word, mut quoted) = (vec![], None::<String>, false);
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            '\\' if quoted => word.get_or_insert_default().push(chars.next()?),
            ' ' | '\t' if !quoted => all.extend(word.take()),
            _ => word.get_or_insert_default().push(c),
        }
    }
    all.extend(word);
    (!quoted).then_some(all)
}

impl Program {
    /// As if someone had picked it from the menu here.
    pub fn start(&self) -> Result<()> {
        run(tokio::process::Command::new(&self.run[0]).args(&self.run[1..]), self.within.as_deref()).with_context(|| say!("It does not start: {}", self.name))
    }

    /// The file with its picture.
    fn icon(&self) -> Option<PathBuf> {
        if self.icon.starts_with('/') {
            return Some(PathBuf::from(&self.icon)).filter(|f| f.is_file());
        }
        let name = [".png", ".svg", ".xpm"].iter().find_map(|e| self.icon.strip_suffix(e)).unwrap_or(&self.icon);
        if name.is_empty() {
            return None;
        }
        let places = places();
        let themes = themes(&places);
        let near = |dir: PathBuf| ["png", "svg"].iter().map(|e| dir.join(format!("{name}.{e}"))).find(|f| f.is_file());
        let themed = themes.iter().find_map(|t| {
            // Large enough to be sharp, and no larger than it has to be.
            ["64", "72", "96", "128", "256", "scalable", "48", "512", "32"].iter().find_map(|s| {
                places.iter().find_map(|p| {
                    let t = p.join("icons").join(t);
                    let square = format!("{s}x{s}");
                    [t.join(&square).join("apps"), t.join(s).join("apps"), t.join("apps").join(&square), t.join("apps").join(s)].into_iter().find_map(near)
                })
            })
        });
        themed.or_else(|| places.iter().find_map(|p| near(p.join("pixmaps"))))
    }

    /// Its picture, small.
    pub fn look(&self) -> Option<RgbaImage> {
        let file = self.icon()?;
        if file.extension().is_some_and(|e| e == "svg") {
            return drawn(&fs::read(file).ok()?);
        }
        Some(image::open(file).ok()?.thumbnail(PICTURE, PICTURE).to_rgba8())
    }

    /// The same as PNG, for other devices.
    pub fn picture(&self) -> Option<Vec<u8>> {
        packed(&self.look()?)
    }
}

/// What people call the program in this file, from the menu if it is there. Empty for those that
/// only fetch something for others.
pub fn called(exe: &Path) -> String {
    let file = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let name = file(exe);
    if ["pipewire", "wireplumber", "xdg-desktop-portal"].iter().any(|s| name.starts_with(s)) {
        return String::new();
    }
    let common = ["/bin", "/usr/bin", "/usr/local/bin"].contains(&exe.parent().and_then(Path::to_str).unwrap_or_default());
    let own = dirs::data_dir().map(|d| d.join("applications"));
    let places = ["/usr/share/applications", "/usr/local/share/applications", "/var/lib/snapd/desktop/applications", "/var/lib/flatpak/exports/share/applications"];
    let entries = places.iter().map(PathBuf::from).chain(own).filter_map(|d| fs::read_dir(d).ok()).flatten().flatten();
    let mut known: Vec<(bool, String)> = entries
        .filter_map(|e| {
            let text = fs::read_to_string(e.path()).ok()?;
            let line = |key: &str| text.lines().take_while(|l| !l.starts_with("[Desktop Action")).find_map(|l| l.strip_prefix(key));
            // A page that looks like a program of its own is not the browser.
            let exec = line("Exec=").filter(|e| !e.contains("--app"))?;
            let run = exec.split_whitespace().map(|w| w.trim_matches('"')).find(|w| !w.contains('=') && file(Path::new(w)) != "env")?;
            // What is started is often only a script beside the program.
            let beside = !common && fs::canonicalize(run).is_ok_and(|r| r.parent() == exe.parent());
            let same = file(Path::new(run)) == name;
            (same || beside).then(|| Some((!same, line("Name=")?.trim().to_string()))).flatten()
        })
        .collect();
    known.sort();
    // Better than nothing, and most often right.
    let plain = || name.chars().take(1).flat_map(char::to_uppercase).chain(name.chars().skip(1)).collect();
    known.into_iter().next().map_or_else(plain, |k| k.1)
}

pub fn packed(picture: &RgbaImage) -> Option<Vec<u8>> {
    let mut png = vec![];
    picture.write_with_encoder(PngEncoder::new_with_quality(&mut png, CompressionType::Best, FilterType::Adaptive)).ok()?;
    Some(png)
}

/// One that a program names: by its file, by the address of that, or as the menu does.
pub fn picture_of(name: &str) -> Option<Vec<u8>> {
    let icon = name.strip_prefix("file://").map_or_else(|| name.into(), written_out);
    Program { icon, ..Default::default() }.picture()
}

/// Addresses have signs like `%20` for what must not be in them.
fn written_out(address: &str) -> String {
    String::from_utf8_lossy(&written(address)).into_owned()
}

/// The same for names of files, in which there may be anything.
pub fn written(address: &str) -> Vec<u8> {
    let (mut out, mut rest) = (vec![], address.as_bytes());
    while let Some((&b, more)) = rest.split_first() {
        let sign = (b == b'%').then(|| more.get(..2)).flatten().and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        out.push(sign.unwrap_or(b));
        rest = if sign.is_some() { &more[2..] } else { more };
    }
    out
}

/// The address of a file.
pub fn address(path: &Path) -> String {
    format!("file://{}", escaped(path))
}

/// As it stands in addresses, and in the bin.
pub fn escaped(path: &Path) -> String {
    let sign = |b: &u8| if b.is_ascii_alphanumeric() || b"/-._~".contains(b) { char::from(*b).to_string() } else { format!("%{b:02X}") };
    path.as_os_str().as_bytes().iter().map(sign).collect()
}

/// The set of this desktop, those it is made from, and the one that every program can count on.
fn themes(places: &[PathBuf]) -> Vec<String> {
    let mut all = vec![THEME.read().clone()];
    let mut i = 0;
    while i < all.len() && all.len() < 12 {
        let index = places.iter().find_map(|p| fs::read_to_string(p.join("icons").join(&all[i]).join("index.theme")).ok());
        let from = index.as_deref().and_then(|t| t.lines().find_map(|l| l.strip_prefix("Inherits="))).unwrap_or_default();
        for t in from.split(',').map(str::trim).filter(|t| !t.is_empty()) {
            if !all.iter().any(|a| a == t) {
                all.push(t.into());
            }
        }
        i += 1;
    }
    all.retain(|t| !t.is_empty() && t != "hicolor");
    all.push("hicolor".into());
    all
}

fn drawn(svg: &[u8]) -> Option<RgbaImage> {
    let tree = usvg::Tree::from_data(svg, &usvg::Options::default()).ok()?;
    let (size, side) = (tree.size(), PICTURE as f32);
    let k = side / size.width().max(size.height());
    let (x, y) = ((side - size.width() * k) / 2.0, (side - size.height() * k) / 2.0);
    let mut on = tiny_skia::Pixmap::new(PICTURE, PICTURE)?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(k, k).post_translate(x, y), &mut on.as_mut());
    let dots = on.pixels().iter().map(|p| p.demultiply()).flat_map(|c| [c.red(), c.green(), c.blue(), c.alpha()]);
    RgbaImage::from_raw(PICTURE, PICTURE, dots.collect())
}

/// Something the user wrote, as a terminal would run it.
pub fn command(line: &str) -> Result<()> {
    run(tokio::process::Command::new("sh").arg("-c").arg(line), None)
}

/// A link, a file or a folder, with the program that the user has for it.
pub fn open(what: impl AsRef<OsStr>) -> io::Result<()> {
    let mut failed = None;
    // Which of these there is differs from desktop to desktop.
    for mut c in ::open::commands(what) {
        let started = driver::not_for(&mut c).process_group(0).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        let mut child = match started {
            Ok(c) => c,
            Err(e) => {
                failed.get_or_insert(e);
                continue;
            }
        };
        // Whoever finds no program says so at once. Others may stay as long as what they opened.
        let until = Instant::now() + OPENS;
        loop {
            match child.try_wait()? {
                Some(s) if s.success() => return Ok(()),
                Some(s) => {
                    failed = Some(io::Error::other(format!("{} says {s}", c.get_program().display())));
                    break;
                }
                None if Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
                None => {
                    std::thread::spawn(move || child.wait());
                    return Ok(());
                }
            }
        }
    }
    Err(failed.unwrap_or_else(|| io::Error::other("there is no program for it")))
}

fn run(c: &mut tokio::process::Command, within: Option<&Path>) -> Result<()> {
    driver::not_for(c.as_std_mut());
    if let Some(d) = within.map(Path::to_path_buf).or_else(dirs::home_dir) {
        c.current_dir(d);
    }
    // It goes on without Wunoo.
    match c.process_group(0).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => bail!("it is not there any more"),
        started => started.map(drop).map_err(Into::into),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted() -> Wanted {
        Wanted { tongues: vec!["pt_PT".into(), "pt".into()], desktops: vec!["ubuntu".into(), "GNOME".into()] }
    }

    #[test]
    fn programs_have_names() {
        assert_eq!(called(Path::new("/usr/bin/wireplumber")), "");
        assert_eq!(called(Path::new("/opt/some-thing/unheardof")), "Unheardof");
    }

    #[test]
    fn reads_an_entry() {
        let text = "[Desktop Entry]\nType=Application\nName=Files\nName[pt]=Ficheiros\nIcon=org.gnome.Nautilus\nExec=nautilus --new-window %U\n\
                    OnlyShowIn=GNOME;Unity;\n[Desktop Action new]\nName=Another\nExec=other\n";
        let p = read("n.desktop", text, &wanted()).unwrap();
        assert_eq!((p.name.as_str(), p.icon.as_str()), ("Ficheiros", "org.gnome.Nautilus"));
        assert_eq!(p.run, ["nautilus", "--new-window"]);
        for more in ["NoDisplay=true", "Hidden=true", "Terminal=true", "OnlyShowIn=KDE;", "NotShowIn=GNOME;", "TryExec=/no/such/program", "Type=Link"] {
            // What is said last counts.
            let text = text.replace("[Desktop Action", &format!("{more}\n[Desktop Action"));
            assert_eq!(read("n.desktop", &text, &wanted()), None, "{more}");
        }
    }

    #[test]
    fn addresses_lead_back_to_the_file() {
        let path = "/a b/\u{e7}%;.png";
        assert_eq!(address(Path::new(path)), "file:///a%20b/%C3%A7%25%3B.png");
        assert_eq!(written(&address(Path::new(path))), format!("file://{path}").as_bytes());
    }

    #[test]
    fn takes_a_line_apart() {
        let run = |e: &str| read("x.desktop", &format!("[Desktop Entry]\nType=Application\nName=X y\nExec={e}\n"), &wanted()).map(|p| p.run);
        assert_eq!(run(r#""/opt/My App/run" --title "a \\"b\\" \\$c" 100%% %f"#).unwrap(), ["/opt/My App/run", "--title", r#"a "b" $c"#, "100%"]);
        assert_eq!(run("env A=1 x --name %c").unwrap(), ["env", "A=1", "x", "--name", "X y"]);
        assert_eq!(run(r#"x "" y"#).unwrap(), ["x", "", "y"]);
        assert_eq!(run(r#"x "never ends"#), None);
        assert_eq!(run("%U"), None);
    }

    #[test]
    fn reads_an_address() {
        assert_eq!(written_out("/tmp/a%20b%C3%A9.png"), "/tmp/a bé.png");
        assert_eq!(written_out("/tmp/100%"), "/tmp/100%");
        assert_eq!(written_out("/tmp/%zz%2"), "/tmp/%zz%2");
    }

    #[test]
    #[ignore = "looks at the programs of this computer"]
    fn sees_programs() {
        let all = all();
        let with = all.iter().filter(|p| p.icon().is_some()).count();
        println!("{} programs, {with} with a picture", all.len());
        for p in all.iter().filter(|p| p.icon().is_none()) {
            println!("  none: {} ({})", p.name, p.icon);
        }
        assert!(!all.is_empty());
    }
}
