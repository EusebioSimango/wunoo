//! What is agreed with a phone that shows its screen, by the rules of Wi-Fi Display: RTSP, where
//! both sides ask and answer. Nothing here knows about sockets.

use std::collections::HashMap;

/// A phone has much less to say at once.
const LONGEST: usize = 64 * 1024;

/// What to do now.
#[derive(Debug, PartialEq)]
pub enum Do {
    Say(String),
    /// It takes the mouse and the keyboard at this port.
    Hands(u16),
    /// So many pixels wide and high are the pictures, and the places on them.
    Size(u32, u32),
    /// The pictures are about to come.
    Begun,
    End,
}

pub struct Talk {
    /// Where the pictures are to go.
    port: u16,
    /// Whether this computer knows AAC.
    aac: bool,
    came: Vec<u8>,
    asked: HashMap<u32, &'static str>,
    n: u32,
    url: String,
    session: Option<String>,
}

struct Message {
    first: String,
    heads: HashMap<String, String>,
    body: String,
}

impl Talk {
    pub fn new(port: u16, aac: bool) -> Self {
        Self { port, aac, came: vec![], asked: HashMap::new(), n: 0, url: String::new(), session: None }
    }

    /// This came from the phone.
    pub fn take(&mut self, data: &[u8]) -> Vec<Do> {
        self.came.extend_from_slice(data);
        let mut out = vec![];
        loop {
            match cut(&mut self.came) {
                Ok(Some(m)) => self.on(m, &mut out),
                Ok(None) => return out,
                Err(()) => {
                    out.push(Do::End);
                    return out;
                }
            }
        }
    }

    /// Something was lost, so only a whole picture helps.
    pub fn want_key(&mut self) -> Option<String> {
        self.session.is_some().then(|| self.ask("SET_PARAMETER", "wfd_idr_request\r\n"))
    }

    /// The user has seen enough.
    pub fn stop(&mut self) -> Option<String> {
        self.session.is_some().then(|| self.ask("TEARDOWN", ""))
    }

    fn on(&mut self, m: Message, out: &mut Vec<Do>) {
        let n = m.heads.get("cseq").cloned().unwrap_or_default();
        if m.first.starts_with("RTSP/") {
            let what = n.parse().ok().and_then(|n| self.asked.remove(&n));
            if m.first.split_whitespace().nth(1) != Some("200") {
                // It may not know how to send a whole picture. Without the others nothing comes.
                if matches!(what, Some("SETUP" | "PLAY")) {
                    out.push(Do::End);
                }
                return;
            }
            match what {
                Some("SETUP") => {
                    let id = m.heads.get("session").and_then(|s| s.split(';').next()).unwrap_or_default();
                    self.session = Some(clean(id));
                    let play = self.ask("PLAY", "");
                    out.push(Do::Say(play));
                }
                Some("PLAY") => out.push(Do::Begun),
                _ => {}
            }
            return;
        }
        let ok = |body: &str| Do::Say(message("RTSP/1.0 200 OK", &[format!("CSeq: {}", clean(&n))], body));
        match m.first.split(' ').next().unwrap_or_default() {
            "OPTIONS" => {
                let heads = [format!("CSeq: {}", clean(&n)), "Public: org.wfa.wfd1.0, GET_PARAMETER, SET_PARAMETER".into()];
                out.push(Do::Say(message("RTSP/1.0 200 OK", &heads, "")));
                out.push(Do::Say(self.request("OPTIONS", "*", &["Require: org.wfa.wfd1.0".into()], "")));
            }
            "GET_PARAMETER" => {
                let all = m.body.split_whitespace().map(|p| format!("{p}: {}\r\n", self.has(p)));
                out.push(ok(&all.collect::<String>()));
            }
            "SET_PARAMETER" => {
                out.push(ok(""));
                for (k, v) in m.body.lines().filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim(), v.trim())) {
                    match k {
                        "wfd_presentation_URL" => self.url = clean(v.split_whitespace().next().unwrap_or_default()),
                        "wfd_video_formats" => out.extend(size(v).map(|(w, h)| Do::Size(w, h))),
                        "wfd_uibc_capability" => out.extend(v.rsplit_once("port=").and_then(|(_, p)| p.trim().parse().ok()).filter(|p| *p != 0).map(Do::Hands)),
                        "wfd_trigger_method" if v == "SETUP" => {
                            let way = format!("Transport: RTP/AVP/UDP;unicast;client_port={}", self.port);
                            let url = self.url.clone();
                            out.push(Do::Say(self.request("SETUP", &url, &[way], "")));
                        }
                        "wfd_trigger_method" if v == "TEARDOWN" => out.push(Do::End),
                        _ => {}
                    }
                }
            }
            _ => out.push(Do::Say(message("RTSP/1.0 405 Method Not Allowed", &[format!("CSeq: {}", clean(&n))], ""))),
        }
    }

    /// What this computer can do, as far as it is asked. `none` is an answer to everything.
    fn has(&self, what: &str) -> String {
        match what {
            // H.264 up to 1920x1080, with 30 and 60 pictures a second. DeX has only 30 of them, and
            // whoever offers nothing but 60 gets 640x480.
            "wfd_video_formats" => "40 00 02 10 000001E1 00000000 00000000 00 0000 0000 00 none none".into(),
            "wfd_audio_codecs" => if self.aac { "LPCM 00000002 00, AAC 00000001 00" } else { "LPCM 00000002 00" }.into(),
            "wfd_client_rtp_ports" => format!("RTP/AVP/UDP;unicast {} 0 mode=play", self.port),
            "wfd_uibc_capability" => "input_category_list=GENERIC, HIDC;generic_cap_list=Keyboard, Mouse, SingleTouch;hidc_cap_list=Keyboard/USB, Mouse/USB;port=none".into(),
            "wfd_sec_dex_support" | "wfd_sec_dex_mouse_support" => "yes".into(),
            _ => "none".into(),
        }
    }

    fn ask(&mut self, method: &'static str, body: &str) -> String {
        let session = self.session.iter().map(|s| format!("Session: {s}")).collect::<Vec<_>>();
        let url = self.url.clone();
        self.request(method, &url, &session, body)
    }

    fn request(&mut self, method: &'static str, to: &str, heads: &[String], body: &str) -> String {
        self.n += 1;
        self.asked.insert(self.n, method);
        let heads: Vec<_> = [format!("CSeq: {}", self.n)].into_iter().chain(heads.iter().cloned()).collect();
        message(&format!("{method} {to} RTSP/1.0"), &heads, body)
    }
}

/// Which of the sizes in `wfd_video_formats` the phone has chosen.
fn size(formats: &str) -> Option<(u32, u32)> {
    match u32::from_str_radix(formats.split_whitespace().nth(4)?, 16).ok()? {
        1 => Some((640, 480)),
        0x20 | 0x40 => Some((1280, 720)),
        0x80 | 0x100 => Some((1920, 1080)),
        _ => None,
    }
}

fn message(first: &str, heads: &[String], body: &str) -> String {
    let mut m = format!("{first}\r\n");
    heads.iter().for_each(|h| m += &format!("{h}\r\n"));
    if !body.is_empty() {
        m += &format!("Content-Type: text/parameters\r\nContent-Length: {}\r\n", body.len());
    }
    m + "\r\n" + body
}

/// What goes back into a line must not begin another one.
fn clean(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_graphic()).collect()
}

/// The first whole message, if there is one. An error if it is none.
fn cut(from: &mut Vec<u8>) -> Result<Option<Message>, ()> {
    // Between two of them there may be empty lines.
    let begins = from.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(from.len());
    from.drain(..begins);
    let Some(end) = from.windows(4).position(|w| w == b"\r\n\r\n") else {
        return if from.len() > LONGEST { Err(()) } else { Ok(None) };
    };
    let head = String::from_utf8_lossy(&from[..end]).into_owned();
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or_default().to_string();
    let heads: HashMap<_, _> = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string())).collect();
    let long = match heads.get("content-length") {
        Some(l) => l.parse::<usize>().ok().filter(|l| *l <= LONGEST).ok_or(())?,
        None => 0,
    };
    let whole = end + 4 + long;
    if from.len() < whole {
        return Ok(None);
    }
    let body = String::from_utf8_lossy(&from[end + 4..whole]).into_owned();
    from.drain(..whole);
    Ok(Some(Message { first, heads, body }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(d: &Do) -> &str {
        match d {
            Do::Say(s) => s,
            d => panic!("{d:?}"),
        }
    }

    /// As a Galaxy S21 Ultra with One UI 6.1 goes about it.
    #[test]
    fn a_phone_with_dex_gets_what_it_asks_for() {
        let mut t = Talk::new(41028, true);
        let r = t.take(b"OPTIONS * RTSP/1.0\r\nCSeq: 1\r\nRequire: org.wfa.wfd1.0\r\n\r\n");
        assert!(said(&r[0]).starts_with("RTSP/1.0 200 OK\r\nCSeq: 1\r\nPublic: org.wfa.wfd1.0"));
        assert!(said(&r[1]).starts_with("OPTIONS * RTSP/1.0\r\nCSeq: 1\r\n"));
        assert_eq!(t.take(b"RTSP/1.0 200 OK\r\nCSeq: 1\r\n\r\n"), []);

        let body = "wfd_video_formats\r\nwfd_client_rtp_ports\r\nwfd_content_protection\r\nwfd_sec_dex_support\r\n";
        let ask = format!("GET_PARAMETER rtsp://localhost/wfd1.0 RTSP/1.0\r\nCSeq: 2\r\nContent-Type: text/parameters\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        // In two parts, as a network may bring it.
        assert_eq!(t.take(&ask.as_bytes()[..70]), []);
        let r = t.take(&ask.as_bytes()[70..]);
        let (head, body) = said(&r[0]).split_once("\r\n\r\n").unwrap();
        assert!(head.contains(&format!("Content-Length: {}", body.len())));
        assert!(body.contains("wfd_client_rtp_ports: RTP/AVP/UDP;unicast 41028 0 mode=play\r\n"));
        assert!(body.contains("wfd_content_protection: none\r\n") && body.contains("wfd_sec_dex_support: yes\r\n"));

        assert!(!Talk::new(1, false).has("wfd_audio_codecs").contains("AAC"));

        let set = |n: u32, body: &str| format!("SET_PARAMETER rtsp://localhost/wfd1.0 RTSP/1.0\r\nCSeq: {n}\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        let r = t.take(set(3, "wfd_video_formats: 00 00 02 10 00000080 00000000 00000000 00 0000 0000 00 none none\r\nwfd_uibc_capability: input_category_list=GENERIC, HIDC;hidc_cap_list=Keyboard/USB;port=45887\r\nwfd_presentation_URL: rtsp://192.168.49.1/wfd1.0/streamid=0 none\r\n").as_bytes());
        assert_eq!(r[1..], [Do::Size(1920, 1080), Do::Hands(45887)]);
        assert!(t.want_key().is_none() && t.stop().is_none());
        let r = t.take(set(4, "wfd_trigger_method: SETUP\r\n").as_bytes());
        assert!(said(&r[1]).starts_with("SETUP rtsp://192.168.49.1/wfd1.0/streamid=0 RTSP/1.0\r\nCSeq: 2\r\nTransport: RTP/AVP/UDP;unicast;client_port=41028\r\n"));
        let r = t.take(b"RTSP/1.0 200 OK\r\nCSeq: 2\r\nSession: 1804289383;timeout=30\r\n\r\n");
        assert!(said(&r[0]).starts_with("PLAY rtsp://192.168.49.1/wfd1.0/streamid=0 RTSP/1.0\r\nCSeq: 3\r\nSession: 1804289383\r\n"));
        assert_eq!(t.take(b"RTSP/1.0 200 OK\r\nCSeq: 3\r\n\r\n"), [Do::Begun]);
        assert!(t.want_key().unwrap().ends_with("\r\n\r\nwfd_idr_request\r\n"));

        // It asks now and then whether anybody is still there.
        let r = t.take(b"GET_PARAMETER rtsp://localhost/wfd1.0 RTSP/1.0\r\nCSeq: 5\r\n\r\n");
        assert_eq!(said(&r[0]), "RTSP/1.0 200 OK\r\nCSeq: 5\r\n\r\n");
        assert_eq!(t.take(set(6, "wfd_trigger_method: TEARDOWN\r\n").as_bytes())[1], Do::End);
    }

    #[test]
    fn nonsense_ends_it() {
        assert_eq!(Talk::new(1, false).take(b"SET_PARAMETER x RTSP/1.0\r\nContent-Length: 99999999999\r\n\r\n"), [Do::End]);
        assert_eq!(Talk::new(1, false).take(&vec![b'x'; LONGEST + 1]), [Do::End]);
        // Without a port there are no hands.
        let body = "wfd_uibc_capability: port=none\r\n";
        assert_eq!(Talk::new(1, false).take(format!("SET_PARAMETER x RTSP/1.0\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).len(), 1);
    }
}
