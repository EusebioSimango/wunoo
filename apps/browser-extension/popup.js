const api = globalThis.browser ?? globalThis.chrome;
const app = document.getElementById("app");

const el = (tag, cls, text) => {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text) e.textContent = text;
  return e;
};
const clock = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`;

// What it is called in the language of the browser. scripts/words.py puts that here, out of lang/.
const lang = api.i18n.getUILanguage().split("-")[0];
const words = await fetch("words.json").then((r) => r.json()).then((all) => all[lang] ?? {}, () => ({}));
const say = (text, ...rest) => (words[text] ?? text).replaceAll(/\{(\d*)\}/g, (_, n) => (n ? rest[n] : rest.shift()) ?? "");

api.runtime.sendMessage({ type: "popup" }).then((s) => {
  if (!s.connected) {
    app.append(el("p", "", say("Wunoo is not running on this computer. Open it, then try again.")));
    return;
  }
  if (!s.devices.length) {
    app.append(el("p", "", say("Pair a device in the Wunoo window first.")));
    return;
  }
  const online = s.devices.filter((d) => d.online);
  const page = /^https?:/.test(s.tab.url ?? "");
  const here = el("div", "here");
  here.append(el("div", "title", s.player?.title || s.tab.title || say("This page")));
  here.append(el("div", "sub", s.player ? say("{}, at {}", s.player.site, clock(s.player.position)) : ""));
  const there = el("div", "there");
  const button = (label, cls, msg) => {
    const b = el("button", cls, label);
    b.disabled = !online.length;
    b.onclick = () => api.runtime.sendMessage(msg).then(() => close());
    there.append(b);
  };
  const go = (d) => s.player
    ? { type: "continue", id: s.player.id, to: d.id }
    : { type: "send_page", url: s.tab.url, title: s.tab.title, to: d.id };
  if (online.length > 1) {
    // What was asked in one line, then one button per device.
    if (s.player || page) {
      there.append(el("div", "", s.player ? say("Continue on") : say("Send page to")));
      for (const d of online) button(d.name, "", go(d));
    }
  } else {
    const d = online[0] ?? s.devices[0];
    if (s.player) button(say("Continue on {}", d.name), "", go(d));
    if (page) button(say("Send page to {}", d.name), s.player ? "quiet" : "", { type: "send_page", url: s.tab.url, title: s.tab.title, to: d.id });
    if (!online.length) there.append(el("div", "", s.devices.length > 1 ? say("Your devices are out of reach") : say("{} is out of reach", d.name)));
  }
  app.append(here, there);
});
