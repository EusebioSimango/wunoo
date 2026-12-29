import { say } from './Say';
import { Line, Msg, News } from './Told';

/** One conversation, or whatever else came in on another device. */
@ObservedV2
export class Chat {
  readonly peer: string;
  @Trace news: News;
  /** Written here, and that device has not said yet what became of it. */
  @Trace sending: string[] = [];
  @Trace lost: string = '';
  /** Nobody has looked at it here since it changed. */
  @Trace fresh: boolean = false;

  constructor(peer: string, news: News) {
    this.peer = peer;
    this.news = news;
  }

  get id(): string {
    return `${this.peer}|${this.news.key}`;
  }

  /** What an answer goes to. Empty if there is no way to answer. */
  get reply(): string {
    return this.news.actions.find(a => a.reply)?.id ?? '';
  }

  get lines(): Line[] {
    const n = this.news;
    return n.conversation.length > 0 ? n.conversation : [{ sender: n.title, text: n.text, time_ms: n.time_ms }];
  }

  get last(): string {
    return this.sending[this.sending.length - 1] ?? this.lines[this.lines.length - 1].text;
  }
}

/** What comes in on the other devices, and can be answered here. It is only in memory: nothing of it is kept. */
@ObservedV2
export class Chats {
  @Trace all: Chat[] = [];
  @Trace on: boolean = false;
  /** The one that is open. */
  @Trace open: string = '';
  private readonly send: (peer: string, msg: Msg) => boolean;
  /** What a device has said again since it is back. */
  private told: Set<string> = new Set();

  constructor(send: (peer: string, msg: Msg) => boolean) {
    this.send = send;
  }

  get fresh(): number {
    return this.all.filter(c => c.fresh).length;
  }

  look(id: string): void {
    this.open = id;
    const c = this.all.find(o => o.id === id);
    if (c !== undefined) {
      c.fresh = false;
    }
  }

  connected(peer: string): void {
    if (!this.on) {
      return;
    }
    const before = this.all.filter(c => c.peer === peer).map(c => c.id);
    before.forEach(id => this.told.delete(id));
    if (this.send(peer, { t: 'news_ask', on: true })) {
      // It says again what is still there. What it does not is gone.
      setTimeout(() => {
        this.all = this.all.filter(c => !before.includes(c.id) || this.told.has(c.id) || c.id === this.open);
      }, 10000);
    }
  }

  disconnected(peer: string): void {
    for (const c of this.all) {
      if (c.peer === peer && c.sending.length > 0) {
        c.lost = c.sending[0];
        c.sending = [];
      }
    }
  }

  only(peers: string[]): void {
    if (this.all.some(c => !peers.includes(c.peer))) {
      this.all = this.all.filter(c => peers.includes(c.peer));
    }
  }

  /** Returns whether somebody should hear of it. */
  posted(peer: string, n: News): boolean {
    // Calls are told apart from this.
    if (!this.on || n.is_call) {
      return false;
    }
    const id = `${peer}|${n.key}`;
    this.told.add(id);
    const old = this.all.find(c => c.id === id);
    // On a phone much is only there to be there.
    if (old === undefined && n.silent && n.conversation.length === 0 && !n.actions.some(a => a.reply)) {
      return false;
    }
    const c = old ?? new Chat(peer, n);
    const said = old === undefined ? '' : JSON.stringify(c.lines);
    c.news = n;
    const lines = c.lines;
    const fresh = JSON.stringify(lines) !== said;
    c.sending = c.sending.filter(t => !lines.some(l => l.sender === null && l.text === t));
    // Nobody has to be told what they wrote themselves.
    const theirs = lines[lines.length - 1].sender !== null;
    if (fresh && theirs && this.open !== id) {
      c.fresh = true;
    }
    const all = old === undefined ? [c].concat(this.all) : this.all.slice();
    this.all = all.sort((a, b) => b.news.time_ms - a.news.time_ms).slice(0, 100);
    return fresh && theirs && !n.silent;
  }

  removed(peer: string, key: string): void {
    const id = `${peer}|${key}`;
    // It is gone there because it was read, but whoever reads it here is not done yet.
    if (id !== this.open) {
      this.all = this.all.filter(c => c.id !== id);
    }
  }

  answer(c: Chat, text: string): void {
    c.lost = '';
    if (this.send(c.peer, { t: 'notification_act', key: c.news.key, action: c.reply, text: text })) {
      c.sending.push(text);
    } else {
      c.lost = text;
    }
  }

  answered(peer: string, key: string, text: string, ok: boolean): void {
    const c = this.all.find(o => o.id === `${peer}|${key}`);
    const at = c?.sending.indexOf(text) ?? -1;
    if (c === undefined || at < 0) {
      return;
    }
    c.sending.splice(at, 1);
    if (!ok) {
      c.lost = text;
    } else if (!c.lines.some(l => l.sender === null && l.text === text)) {
      // It stays to be seen, also where the other app does not say it again.
      const n = c.news;
      const mine: Line = { sender: null, text: text, time_ms: Date.now() };
      c.news = {
        key: n.key, app: n.app, title: n.title, text: n.text, time_ms: n.time_ms, silent: n.silent, is_call: n.is_call,
        actions: n.actions, conversation: c.lines.concat([mine]), icon: n.icon
      };
    }
  }

  dismiss(c: Chat): void {
    this.send(c.peer, { t: 'notification_dismiss', key: c.news.key });
    this.all = this.all.filter(o => o !== c);
  }
}

/** Somebody calls on another phone, or talks there. */
export interface Call {
  peer: string;
  who: string;
  app: string;
  rings: boolean;
}

export function callOf(peer: string, m: Msg): Call | undefined {
  if (m.phase === undefined || m.phase === 'idle') {
    return undefined;
  }
  const who = m.name !== undefined && m.name !== '' ? m.name : m.number !== undefined && m.number !== '' ? m.number : say("Unknown number");
  return { peer: peer, who: who, app: m.app ?? '', rings: m.phase === 'ringing' };
}
