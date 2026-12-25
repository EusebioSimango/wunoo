const api = globalThis.browser ?? globalThis.chrome;
const app = document.getElementById("app");

const el = (tag, cls, text) => {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text) e.textContent = text;
  return e;
};
const clock = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`;

api.runtime.sendMessage({ type: "popup" }).then((s) => {
  if (!s.connected) {
    app.append(el("p", "", "Wunoo is not running on this computer. Open it, then try again."));
    return;
  }
  if (!s.devices.length) {
    app.append(el("p", "", "Pair your phone in the Wunoo window first."));
    return;
  }
  const d = s.devices.find((d) => d.online) ?? s.devices[0];
  const here = el("div", "here");
  here.append(el("div", "title", s.player?.title || s.tab.title || "This page"));
  here.append(el("div", "sub", s.player ? `${s.player.site}, at ${clock(s.player.position)}` : ""));
  const there = el("div", "there");
  const button = (label, cls, msg) => {
    const b = el("button", cls, label);
    b.disabled = !d.online;
    b.onclick = () => api.runtime.sendMessage(msg).then(() => close());
    there.append(b);
  };
  if (s.player) button(`Continue on ${d.name}`, "", { type: "continue", id: s.player.id });
  if (/^https?:/.test(s.tab.url ?? "")) {
    button(`Send page to ${d.name}`, s.player ? "quiet" : "", { type: "send_page", url: s.tab.url, title: s.tab.title, to: d.id });
  }
  if (!d.online) there.append(el("div", "", `${d.name} is out of reach`));
  app.append(here, there);
});
