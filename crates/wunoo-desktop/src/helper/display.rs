//! `wunoo-display`: makes this computer a wireless display that phones find, and links the one
//! phone that the user says yes to. Runs as root, started by Wunoo, see `linux/display/link.rs`.
//!
//! It takes no names, no paths and no addresses from whoever starts it: only "yes", "no" and
//! "stop", a line each. It tells what happens in lines, too. When it is told to stop, or nobody
//! listens any more, it puts back all it has changed:
//!
//! - what the running Wi-Fi service says about this computer
//! - a direct link to the phone, made by NetworkManager and never used for the internet
//! - one rule of the firewall, for the pictures that come over such a link

#[cfg(target_os = "linux")]
mod it {
    use std::{
        fs,
        io::{self, Read, Write},
        os::{
            fd::AsRawFd,
            unix::{ffi::OsStrExt, net::UnixDatagram},
        },
        path::{Path, PathBuf},
        process::{Child, Command, Stdio},
        sync::atomic::{AtomicBool, Ordering::Relaxed},
        thread::sleep,
        time::{Duration, Instant},
    };

    include!("words.rs");

    type Result<T> = std::result::Result<T, String>;

    /// A display that is free, and listens at port 7236.
    const DISPLAY: &str = "000600111c44012c";
    const LINK: &str = "Wunoo display";
    const SERVICE: &str = "/run/wpa_supplicant";
    const DEVICE: &str = "p2p-dev-";
    /// Nobody has asked for so long.
    const PATIENCE: Duration = Duration::from_secs(15 * 60);
    const MS: fn(u64) -> Duration = Duration::from_millis;

    static ENDED: AtomicBool = AtomicBool::new(false);

    extern "C" fn end(_: libc::c_int) {
        ENDED.store(true, Relaxed);
    }

    pub fn main() {
        if std::env::args().nth(1).as_deref() == Some("--version") {
            println!("{VERSION}");
            return;
        }
        // SAFETY: only asks, and sets a handler that does no more than to set a flag.
        unsafe {
            if libc::geteuid() != 0 {
                eprintln!("Wunoo starts this itself.");
                std::process::exit(1);
            }
            for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
                libc::signal(s, end as *const () as libc::sighandler_t);
            }
        }
        let mut user = User::default();
        let r = Display::begin().and_then(|mut d| d.run(&mut user));
        if let Err(e) = r {
            user.tell(&format!("sorry {e}"));
        }
    }

    /// Whoever started this. Only their first word counts, and only for a moment.
    #[derive(Default)]
    struct User {
        came: Vec<u8>,
        gone: bool,
    }

    #[derive(PartialEq)]
    enum Word {
        Yes,
        No,
    }

    impl User {
        fn tell(&mut self, line: &str) {
            let mut out = io::stdout().lock();
            if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
                self.gone = true;
            }
        }

        /// Waits so long for something from them, or on `also`.
        fn hear(&mut self, wait: Duration, also: Option<&UnixDatagram>) -> Option<Word> {
            if let Some(w) = self.word() {
                return Some(w);
            }
            let input = io::stdin().as_raw_fd();
            let fd = |fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
            let mut fds = [fd(if self.gone { -1 } else { input }), fd(also.map_or(-1, AsRawFd::as_raw_fd))];
            // SAFETY: two of them, as it is told.
            if unsafe { libc::poll(fds.as_mut_ptr(), 2, wait.as_millis() as libc::c_int) } > 0 && fds[0].revents != 0 {
                let mut b = [0; 64];
                match io::stdin().lock().read(&mut b) {
                    Ok(0) | Err(_) => self.gone = true,
                    Ok(n) => self.came.extend(&b[..n]),
                }
            }
            if self.came.len() > 1024 {
                self.gone = true;
            }
            self.word()
        }

        /// The next one, if a whole line of it is here.
        fn word(&mut self) -> Option<Word> {
            let end = self.came.iter().position(|b| *b == b'\n')?;
            match self.came.drain(..=end).collect::<Vec<_>>().trim_ascii() {
                b"yes" => Some(Word::Yes),
                b"no" => Some(Word::No),
                b"stop" => {
                    self.gone = true;
                    None
                }
                _ => None,
            }
        }

        fn has_enough(&self) -> bool {
            self.gone || ENDED.load(Relaxed)
        }
    }

    /// The Wi-Fi service, by the socket it has for such things.
    struct Wifi {
        s: UnixDatagram,
        own: PathBuf,
        news: Vec<String>,
    }

    impl Wifi {
        fn open(device: &str) -> Result<Self> {
            let own = PathBuf::from(format!("/run/wunoo-display-{}", std::process::id()));
            let _ = fs::remove_file(&own);
            let s = UnixDatagram::bind(&own).and_then(|s| {
                s.connect(Path::new(SERVICE).join(device))?;
                s.set_read_timeout(Some(Duration::from_secs(3)))?;
                Ok(s)
            });
            match s {
                Ok(s) => Ok(Self { s, own, news: vec![] }),
                Err(e) => {
                    let _ = fs::remove_file(&own);
                    Err(format!("The Wi-Fi of this computer cannot be asked: {e}"))
                }
            }
        }

        fn take(&mut self) -> io::Result<String> {
            let mut b = vec![0; 8192];
            let n = self.s.recv(&mut b)?;
            Ok(String::from_utf8_lossy(&b[..n]).trim().to_string())
        }

        fn ask(&mut self, what: &str) -> String {
            if self.s.send(what.as_bytes()).is_err() {
                return "FAIL".into();
            }
            loop {
                match self.take() {
                    Ok(n) if n.starts_with('<') => self.news.push(n),
                    Ok(a) => return a,
                    Err(_) => return "FAIL".into(),
                }
            }
        }

        fn must(&mut self, what: &str) -> Result<()> {
            let a = self.ask(what);
            if a.contains("FAIL") || a.contains("UNKNOWN") {
                let what: Vec<_> = what.split(' ').take(2).collect();
                return Err(format!("The Wi-Fi of this computer cannot be a display ({})", what.join(" ")));
            }
            Ok(())
        }

        /// What it has said on its own since then.
        fn news(&mut self) -> Vec<String> {
            let _ = self.s.set_nonblocking(true);
            while let Ok(n) = self.take() {
                self.news.push(n);
            }
            let _ = self.s.set_nonblocking(false);
            std::mem::take(&mut self.news)
        }
    }

    impl Drop for Wifi {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.own);
        }
    }

    struct Display {
        wifi: Wifi,
        /// The one that links directly, and the one it belongs to.
        device: String,
        usual: String,
        ways: String,
        rule: bool,
        linked: bool,
    }

    impl Display {
        fn begin() -> Result<Self> {
            let none = "This computer has no Wi-Fi that can link directly to a phone, or it is off";
            let all = fs::read_dir(SERVICE).map_err(|_| none)?;
            let mut all: Vec<String> = all.flatten().filter_map(|f| f.file_name().into_string().ok()).filter(|n| n.starts_with(DEVICE)).collect();
            all.sort();
            let device = all.into_iter().next().ok_or(none)?;
            let usual = device[DEVICE.len()..].to_string();
            let mut wifi = Wifi::open(&device)?;
            let ways = Some(wifi.ask("GET config_methods")).filter(|w| !w.contains("FAIL")).unwrap_or_default();
            let d = Self { wifi, device, usual, ways, rule: false, linked: false };
            d.tidy(false);
            Ok(d)
        }

        fn run(&mut self, user: &mut User) -> Result<()> {
            let w = &mut self.wifi;
            w.must("ATTACH")?;
            // A tap on the phone is enough then. Otherwise it asks for a number.
            w.must("SET config_methods virtual_push_button")?;
            w.must(&format!("SET device_name {}", name()))?;
            w.must("SET device_type 7-0050F204-1")?;
            w.must("SET wifi_display 1")?;
            w.must(&format!("WFD_SUBELEM_SET 0 {DISPLAY}"))?;
            w.ask("P2P_CANCEL");
            let Some((phone, name)) = self.wait(user)? else { return Ok(()) };
            user.tell(&format!("asks {name}"));
            let yes = loop {
                if user.has_enough() {
                    break false;
                }
                if let Some(w) = user.hear(MS(1000), None) {
                    break w == Word::Yes;
                }
            };
            if !yes {
                self.wifi.ask(&format!("P2P_REJECT {phone}"));
                return Ok(());
            }
            user.tell("linking");
            let (own, phone) = self.link(&phone, user)?;
            user.tell(&format!("linked {phone} {own}"));
            while !user.has_enough() {
                user.hear(Duration::from_secs(60), None);
            }
            Ok(())
        }

        /// Until a phone asks.
        fn wait(&mut self, user: &mut User) -> Result<Option<(String, String)>> {
            let begun = Instant::now();
            let mut until = begun;
            user.tell("visible");
            for turn in 0.. {
                // Phones look on these three. Looking for them and only listening take turns.
                let (channel, only) = ([1, 6, 11][turn / 2 % 3], turn % 2 == 1);
                self.wifi.ask("P2P_STOP_FIND");
                self.wifi.ask(&format!("P2P_SET listen_channel {channel}"));
                let a = self.wifi.ask(if only { "P2P_LISTEN 7" } else { "P2P_FIND 12" });
                if a.contains("FAIL") {
                    // It may be busy for a moment.
                    user.hear(MS(1000), None);
                }
                until = until.max(Instant::now()) + Duration::from_secs(if only { 7 } else { 12 });
                while Instant::now() < until {
                    user.hear(MS(1000), Some(&self.wifi.s));
                    if user.has_enough() {
                        return Ok(None);
                    }
                    if let Some(phone) = self.wifi.news().iter().find_map(|n| who_asks(n)) {
                        let about = self.wifi.ask(&format!("P2P_PEER {phone}"));
                        let name = about.lines().find_map(|l| l.strip_prefix("device_name=")).map(clean).unwrap_or_default();
                        return Ok(Some((phone, if name.is_empty() { "A phone".into() } else { name })));
                    }
                }
                if begun.elapsed() > PATIENCE {
                    break;
                }
            }
            Err("No phone has asked for a while, so this computer is no longer a wireless display".into())
        }

        /// Its own address and that of the phone.
        fn link(&mut self, phone: &str, user: &mut User) -> Result<(String, String)> {
            self.rule = open_firewall(&self.usual, "-I");
            // NetworkManager would close a link that it has not made itself.
            self.linked = true;
            let _ = nmcli(&["connection", "delete", LINK]).status();
            let ies = format!("0x{DISPLAY}");
            let mut add = vec!["connection", "add", "save", "no", "type", "wifi-p2p", "ifname", &self.device, "con-name", LINK, "autoconnect", "no"];
            add.extend(["wifi-p2p.peer", phone, "wifi-p2p.wfd-ies", &ies, "ipv4.method", "auto", "ipv4.never-default", "yes", "ipv4.ignore-auto-dns", "yes", "ipv6.method", "disabled"]);
            if program("firewall-cmd").args(["--state"]).status().is_ok_and(|s| s.success()) {
                add.extend(["connection.zone", "trusted"]);
            }
            let out = nmcli(&add).stderr(Stdio::piped()).output().map_err(|_| "The Wi-Fi of this computer is not run by NetworkManager")?;
            if !out.status.success() {
                return Err(format!("No link to the phone: {}", clean(&String::from_utf8_lossy(&out.stderr))));
            }
            self.wifi.ask("P2P_STOP_FIND");
            let mut up = Ending(nmcli(&["-w", "75", "connection", "up", LINK]).spawn().map_err(|e| e.to_string())?);
            loop {
                if let Some(s) = up.0.try_wait().map_err(|e| e.to_string())? {
                    if s.success() {
                        break;
                    }
                    return Err("The phone did not take the link. Try it once more".into());
                }
                user.hear(MS(200), None);
                if user.has_enough() {
                    return Err("Stopped".into());
                }
            }
            let out = nmcli(&["-g", "GENERAL.IP-IFACE,IP4.ADDRESS", "device", "show", &self.device]).stdout(Stdio::piped()).output().map_err(|e| e.to_string())?;
            let out = String::from_utf8_lossy(&out.stdout).into_owned();
            let mut lines = out.lines().map(str::trim);
            let (Some(device), Some(own)) = (lines.next().filter(|d| is_direct(d, &self.usual)), lines.next().and_then(|a| a.split('/').next()).filter(|a| a.parse::<std::net::Ipv4Addr>().is_ok())) else {
                return Err("The link to the phone has no address".into());
            };
            let first = own.rsplit_once('.').map(|(net, _)| format!("{net}.1")).unwrap_or_default();
            if own != first {
                // The phone gave it, and is the first itself.
                return Ok((own.into(), first));
            }
            let leases = format!("/var/lib/NetworkManager/dnsmasq-{device}.leases");
            for _ in 0..60 {
                let given = fs::read_to_string(&leases).ok().and_then(|l| l.split_whitespace().nth(2).map(String::from));
                if let Some(phone) = given.filter(|a| a.parse::<std::net::Ipv4Addr>().is_ok()) {
                    return Ok((own.into(), phone));
                }
                user.hear(MS(500), None);
                if user.has_enough() {
                    break;
                }
            }
            Err("The phone did not take an address. Turn its Wi-Fi off and on, and try again".into())
        }

        /// Direct links that were left over, as when the last one was cut off.
        fn tidy(&self, all_of_them: bool) {
            let Ok(all) = fs::read_dir("/sys/class/net") else { return };
            for n in all.flatten().map(|f| f.file_name()) {
                // Another program may be using one.
                let used = || fs::read_to_string(Path::new("/sys/class/net").join(&n).join("operstate")).is_ok_and(|s| s.trim() == "up");
                if n.to_str().is_some_and(|n| is_direct(n, &self.usual)) && (all_of_them || !used()) {
                    let _ = netlink::remove(n.as_bytes());
                    sleep(MS(500));
                }
            }
        }
    }

    impl Drop for Display {
        fn drop(&mut self) {
            if self.linked {
                for what in ["down", "delete"] {
                    let _ = nmcli(&["-w", "10", "connection", what, LINK]).status();
                }
                sleep(MS(1000));
                self.tidy(true);
            }
            if self.rule {
                open_firewall(&self.usual, "-D");
            }
            let host = fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
            let ways = std::mem::take(&mut self.ways);
            let back = [
                format!("SET config_methods {ways}"),
                "P2P_STOP_FIND".into(),
                "P2P_EXT_LISTEN".into(),
                "WFD_SUBELEM_SET 0 ".into(),
                "SET wifi_display 0".into(),
                format!("SET device_name {}", host.trim()),
                "SET device_type 1-0050F204-1".into(),
                "DETACH".into(),
            ];
            for b in back {
                self.wifi.ask(&b);
            }
        }
    }

    /// Does not go on when nobody waits for it any more.
    struct Ending(Child);

    impl Drop for Ending {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// As which phones see it. They do not show more than this.
    fn name() -> String {
        let host = fs::read_to_string("/proc/sys/kernel/hostname").map(|h| clean(&h)).unwrap_or_default();
        let name = format!("Wunoo on {host}");
        if host.is_empty() || name.len() > 32 { "Wunoo".into() } else { name }
    }

    /// Of the Wi-Fi `usual`, and made for one other device.
    fn is_direct(name: &str, usual: &str) -> bool {
        let of = format!("p2p-{usual}-");
        // The kernel has no longer names.
        name.len() < 16 && name.starts_with(&of[..of.len().min(14)]) && !name.starts_with(DEVICE)
    }

    /// Names come from others, and go to a line of their own.
    fn clean(s: &str) -> String {
        s.chars().filter(|c| c.is_alphanumeric() || " .,()+-_'".contains(*c)).take(40).collect::<String>().trim().into()
    }

    /// The address of a phone that wants to be linked, if this says so.
    fn who_asks(news: &str) -> Option<String> {
        const WAYS: [&str; 3] = ["P2P-PROV-DISC-PBC-REQ ", "P2P-PROV-DISC-SHOW-PIN ", "P2P-GO-NEG-REQUEST "];
        let (_, rest) = news.split_once('>')?;
        let who = WAYS.iter().find_map(|w| rest.strip_prefix(w))?.split(' ').next()?;
        let parts: Vec<_> = who.split(':').collect();
        (parts.len() == 6 && parts.iter().all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))).then(|| who.into())
    }

    fn program(name: &str) -> Command {
        let mut c = Command::new(name);
        c.env_clear().env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin").env("LC_ALL", "C").current_dir("/").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        c
    }

    fn nmcli(args: &[&str]) -> Command {
        let mut c = program("nmcli");
        c.args(args);
        c
    }

    /// Lets in what a phone sends over a direct link: its pictures, and the question for an address.
    fn open_firewall(usual: &str, how: &str) -> bool {
        let mut from = format!("p2p-{usual}");
        from.truncate(12);
        let ports = format!("67,{PICTURES}");
        program("iptables").args([how, "INPUT", "-i", &format!("{from}+"), "-p", "udp", "-m", "multiport", "--dports", &ports, "-j", "ACCEPT"]).status().is_ok_and(|s| s.success())
    }

    /// Asks the kernel to remove a wireless interface.
    mod netlink {
        use std::{io, os::fd::{AsRawFd, FromRawFd, OwnedFd}};

        const REMOVE: u8 = 8;
        const DEVICE: u16 = 3;

        pub fn remove(name: &[u8]) -> io::Result<()> {
            let name = std::ffi::CString::new(name)?;
            // SAFETY: plain system calls, on a descriptor owned here and with pointers to locals.
            unsafe {
                let device = libc::if_nametoindex(name.as_ptr());
                if device == 0 {
                    return Err(io::Error::last_os_error());
                }
                let fd = libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, libc::NETLINK_GENERIC);
                if fd < 0 {
                    return Err(io::Error::last_os_error());
                }
                let fd = OwnedFd::from_raw_fd(fd);
                let wait = libc::timeval { tv_sec: 3, tv_usec: 0 };
                libc::setsockopt(fd.as_raw_fd(), libc::SOL_SOCKET, libc::SO_RCVTIMEO, (&raw const wait).cast(), size_of_val(&wait) as _);
                // Who takes care of the wireless ones: that has a number of its own on each computer.
                let about = call(&fd, libc::GENL_ID_CTRL as u16, 3, 1, &attribute(2, b"nl80211\0"))?;
                let family = find(&about, 1).ok_or(io::ErrorKind::NotFound)?;
                call(&fd, family, REMOVE, 0, &attribute(DEVICE, &device.to_ne_bytes()))?;
            }
            Ok(())
        }

        fn attribute(kind: u16, data: &[u8]) -> Vec<u8> {
            let mut a = [&(4 + data.len() as u16).to_ne_bytes()[..], &kind.to_ne_bytes(), data].concat();
            a.resize(a.len().next_multiple_of(4), 0);
            a
        }

        /// The number that is in the attribute of this kind.
        pub fn find(mut a: &[u8], kind: u16) -> Option<u16> {
            while a.len() >= 6 {
                let two = |at: usize| u16::from_ne_bytes([a[at], a[at + 1]]);
                if two(2) == kind {
                    return Some(two(4));
                }
                a = a.get(usize::from(two(0)).next_multiple_of(4).max(4)..)?;
            }
            None
        }

        fn call(fd: &OwnedFd, family: u16, what: u8, version: u8, data: &[u8]) -> io::Result<Vec<u8>> {
            // Asks, and wants to know if it went well.
            const FLAGS: u16 = 5;
            const HEAD: usize = 20;
            let m = [&(HEAD as u32 + data.len() as u32).to_ne_bytes()[..], &family.to_ne_bytes(), &FLAGS.to_ne_bytes(), &1u32.to_ne_bytes(), &0u32.to_ne_bytes(), &[what, version, 0, 0], data].concat();
            let mut b = vec![0; 16384];
            // SAFETY: both are as long as it is told.
            let n = unsafe {
                if libc::send(fd.as_raw_fd(), m.as_ptr().cast(), m.len(), 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                libc::recv(fd.as_raw_fd(), b.as_mut_ptr().cast(), b.len(), 0)
            };
            let n = usize::try_from(n).map_err(|_| io::Error::last_os_error())?;
            if n < HEAD {
                return Err(io::ErrorKind::InvalidData.into());
            }
            b.truncate(n);
            if u16::from_ne_bytes([b[4], b[5]]) == libc::NLMSG_ERROR as u16 {
                return match i32::from_ne_bytes([b[16], b[17], b[18], b[19]]) {
                    0 => Ok(vec![]),
                    e => Err(io::Error::from_raw_os_error(-e)),
                };
            }
            Ok(b.split_off(HEAD))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_a_phone_that_asks_is_heard() {
            let mac = "2a:c2:1f:00:11:22";
            assert_eq!(who_asks(&format!("<3>P2P-PROV-DISC-PBC-REQ {mac} p2p_dev_addr={mac} name='x'")).as_deref(), Some(mac));
            assert_eq!(who_asks(&format!("<3>P2P-GO-NEG-REQUEST {mac} dev_passwd_id=4")).as_deref(), Some(mac));
            assert_eq!(who_asks(&format!("<3>P2P-DEVICE-FOUND {mac} name='P2P-GO-NEG-REQUEST '")), None);
            assert_eq!(who_asks("<3>P2P-GO-NEG-REQUEST 2a:c2:1f:00:11;reboot x"), None);
            assert_eq!(who_asks("P2P-GO-NEG-REQUEST"), None);
        }

        #[test]
        fn nobody_can_say_more_than_a_name() {
            assert_eq!(clean("Ana's S21\nlinked 1.2.3.4"), "Ana's S21linked 1.2.3.4");
            assert_eq!(clean(&"x".repeat(200)).len(), 40);
        }

        #[test]
        fn only_direct_links_are_its_own() {
            assert!(is_direct("p2p-wlp44s0-3", "wlp44s0") && is_direct("p2p-wlan0-0", "wlan0"));
            assert!(!is_direct("p2p-dev-wlan0", "wlan0") && !is_direct("wlan0", "wlan0") && !is_direct("p2p-wlan1-0", "wlan0"));
        }

        #[test]
        fn a_number_is_found_among_others() {
            let a = [&[7u16, 2][..], &[0x6162, 0x63], &[6, 1], &[31, 0]].concat();
            let a: Vec<u8> = a.iter().flat_map(|v| v.to_ne_bytes()).collect();
            assert_eq!(netlink::find(&a, 1), Some(31));
            assert_eq!(netlink::find(&a, 9), None);
            assert_eq!(netlink::find(&[0; 64], 9), None);
        }
    }
}

#[cfg(target_os = "linux")]
fn main() {
    it::main();
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("Only for Linux.");
}
