import { Act } from './Told';

/** Keys by their numbers in X11, as in ScreenKey. */
export class Keys {
  static readonly back: number = 0x1008ff26;
  static readonly home: number = 0x1008ff18;
  static readonly apps: number = 0x1008ff7f;
  static readonly backspace: number = 0xff08;
  static readonly tab: number = 0xff09;
  static readonly enter: number = 0xff0d;
  static readonly escape: number = 0xff1b;
  static readonly remove: number = 0xffff;
  static readonly left: number = 0xff51;
  static readonly up: number = 0xff52;
  static readonly right: number = 0xff53;
  static readonly down: number = 0xff54;

  /** The one that makes this letter. */
  static of(c: number): number {
    return (c >= 0x20 && c <= 0x7e) || (c >= 0xa0 && c <= 0xff) ? c : 0x01000000 + c;
  }
}

export interface Spot {
  x: number;
  y: number;
}

function far(a: Spot, b: Spot): number {
  return Math.hypot(a.x - b.x, a.y - b.y);
}

function within(n: number, least: number, most: number): number {
  return Math.min(Math.max(n, least), most);
}

/**
 * The picture of another device, and what fingers and a mouse do on it.
 *
 * On a phone, a finger is a finger. On a computer, a tap is a click, and a finger that moves pulls what is
 * there. One that rests first has the right button, or drags if it moves then. Two bring it closer.
 */
@ObservedV2
export class Glass {
  /** How much closer it is. */
  @Trace zoom: number = 1;
  /** Its middle, seen from the middle of the display. */
  @Trace x: number = 0;
  @Trace y: number = 0;
  /** Of the display. */
  @Trace width: number = 0;
  @Trace height: number = 0;
  /** Of what there is to see. */
  @Trace ofWidth: number = 0;
  @Trace ofHeight: number = 0;
  /** The other device is made for fingers. */
  phone: boolean = false;
  used: boolean = false;
  act: (what: Act) => void = () => {
  };
  touched: () => void = () => {
  };
  tapped: () => void = () => {
  };

  private does: string = '';
  private first: Spot = { x: 0, y: 0 };
  private before: Spot = { x: 0, y: 0 };
  private count: number = 0;
  private rest: number = 0;
  private flight: number = 0;
  private spread: number = 1;
  private middle: Spot = { x: 0, y: 0 };
  private sure: boolean = false;
  private ways: Spot = { x: 1, y: 1 };
  private speed: Spot = { x: 0, y: 0 };
  /** All times are in ms. */
  private moved: number = 0;
  private began: number = 0;
  private last: Spot = { x: 0, y: 0 };
  private lastTime: number = 0;

  @Computed
  get wide(): number {
    return this.ofWidth * this.fits * this.zoom;
  }

  @Computed
  get high(): number {
    return this.ofHeight * this.fits * this.zoom;
  }

  /** How large one dot of it is if all of it is to be seen. */
  @Computed
  get fits(): number {
    return this.ofWidth === 0 || this.ofHeight === 0 ? 0 : Math.min(this.width / this.ofWidth, this.height / this.ofHeight);
  }

  /** The display was turned, or the other one was. */
  size(width: number, height: number, ofWidth: number, ofHeight: number): void {
    this.width = width;
    this.height = height;
    this.ofWidth = ofWidth;
    this.ofHeight = ofHeight;
    this.change({ x: this.x, y: this.y }, this.zoom);
  }

  private change(to: Spot, zoom: number): void {
    this.zoom = within(zoom, 1, 6);
    const x = Math.max(0, (this.ofWidth * this.fits * this.zoom - this.width) / 2);
    const y = Math.max(0, (this.ofHeight * this.fits * this.zoom - this.height) / 2);
    this.x = within(to.x, -x, x);
    this.y = within(to.y, -y, y);
  }

  /** What part of the picture is there. */
  private part(p: Spot): Spot {
    if (this.wide === 0 || this.high === 0) {
      return { x: 0, y: 0 };
    }
    return {
      x: within((p.x - (this.width - this.wide) / 2 - this.x) / this.wide, 0, 1),
      y: within((p.y - (this.height - this.high) / 2 - this.y) / this.high, 0, 1)
    };
  }

  // Fingers. `all` are those that are down, and `time` when it happened.

  down(all: Spot[], time: number): void {
    this.stay();
    this.count = all.length;
    if (all.length === 1) {
      this.first = this.before = all[0];
      this.began = this.moved = time;
      this.does = 'nothing yet';
      this.sure = false;
      this.ways = { x: 1, y: 1 };
      this.speed = { x: 0, y: 0 };
      if (!this.used) {
        this.measure(all);
        return;
      }
      this.touched();
      this.rest = setTimeout(() => this.rested(), this.phone ? 80 : 450);
    } else if (this.does === 'holds' && this.phone) {
      this.two(all);
    } else if (this.does !== 'holds') {
      clearTimeout(this.rest);
      if (this.phone && this.used) {
        this.two(all);
      } else {
        this.does = 'zooms';
        this.measure(all);
      }
    }
  }

  private rested(): void {
    if (this.does !== 'nothing yet') {
      return;
    }
    // On a phone it is up to the phone what that means.
    if (this.phone) {
      this.touch(this.first, true);
      this.does = 'holds';
    } else {
      this.does = 'rests';
    }
  }

  private measure(all: Spot[]): void {
    const a = all[0];
    const b = all[1] ?? a;
    this.middle = { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
    this.spread = Math.max(far(a, b), 1);
  }

  private two(all: Spot[]): void {
    this.does = 'both';
    const a = this.part(all[0]);
    const b = this.part(all[1]);
    this.act({ a: 'both', x: a.x, y: a.y, x2: b.x, y2: b.y });
  }

  move(all: Spot[], time: number): void {
    const now = all[0];
    const before = this.before;
    this.before = now;
    if (this.does === 'both') {
      if (all.length > 1) {
        this.two(all);
      }
      return;
    }
    if (this.does === 'zooms' || !this.used) {
      this.closer(all);
      return;
    }
    const by: Spot = { x: now.x - before.x, y: now.y - before.y };
    if (this.does === 'holds') {
      this.quick(by, time);
      this.go(now);
    } else if (this.does === 'pulls') {
      this.quick({ x: by.x * this.ways.x, y: by.y * this.ways.y }, time);
      this.pull({ x: by.x * this.ways.x, y: by.y * this.ways.y });
    } else if (far(now, this.first) > 10) {
      clearTimeout(this.rest);
      if (this.phone || this.does === 'rests') {
        this.touch(this.first, true);
        this.go(now);
        this.does = 'holds';
        return;
      }
      // Most mean only one way.
      const x = Math.abs(now.x - this.first.x);
      const y = Math.abs(now.y - this.first.y);
      this.ways = { x: y > 2 * x ? 0 : 1, y: x > 2 * y ? 0 : 1 };
      this.does = 'pulls';
    }
  }

  private closer(all: Spot[]): void {
    const m = this.middle;
    const s = this.spread;
    const wasSure = this.sure;
    this.measure(all);
    this.sure = wasSure || Math.abs(this.spread - s) > 10 || far(this.middle, m) > 10;
    if (!this.sure) {
      this.middle = m;
      this.spread = s;
      return;
    }
    // What is between the fingers stays there.
    const zoom = within(this.zoom * (all.length > 1 ? this.spread / s : 1), 1, 6);
    const from: Spot = { x: m.x - this.width / 2, y: m.y - this.height / 2 };
    const k = zoom / this.zoom;
    this.change({ x: from.x - (from.x - this.x) * k + this.middle.x - m.x, y: from.y - (from.y - this.y) * k + this.middle.y - m.y }, zoom);
  }

  /** `all`: those that are still down. `meant`: nothing took the fingers away. */
  up(at: Spot, all: Spot[], time: number, meant: boolean): void {
    if (this.does === 'both') {
      this.act({ a: 'both_up' });
      this.does = 'done';
    }
    if (all.length > 0) {
      if (this.does === 'zooms') {
        this.measure(all);
      }
      return;
    }
    clearTimeout(this.rest);
    const does = this.does;
    this.does = '';
    if (does === 'nothing yet' && !this.used) {
      if (meant && !this.sure) {
        this.tap(at, time);
      }
    } else if (does === 'nothing yet' && meant) {
      this.click(this.first, 'left', time);
    } else if (does === 'rests' && meant) {
      this.click(this.first, 'right', time);
    } else if (does === 'holds') {
      const to = this.part(at);
      const v: Spot = meant && time - this.moved < 80 ? this.speed : { x: 0, y: 0 };
      if (this.phone) {
        this.act({ a: 'fling', x: to.x, y: to.y, vx: v.x / Math.max(this.wide, 1), vy: v.y / Math.max(this.high, 1) });
      } else {
        this.touch(at, false);
      }
    } else if (does === 'pulls' && meant && time - this.moved < 80) {
      this.fly();
    } else if (does === 'zooms' && meant && !this.sure && this.used && this.count === 2 && time - this.began < 450) {
      this.click(this.first, 'right', time);
    }
  }

  /** Two taps bring it closer there, or show all of it again. */
  private tap(at: Spot, time: number): void {
    const again = time - this.lastTime < 350 && far(at, this.last) < 40;
    this.last = at;
    this.lastTime = again ? 0 : time;
    if (!again) {
      this.tapped();
      return;
    }
    const zoom = this.zoom > 1 ? 1 : 2.5;
    const from: Spot = { x: at.x - this.width / 2, y: at.y - this.height / 2 };
    this.change({ x: from.x - from.x * zoom, y: from.y - from.y * zoom }, zoom);
  }

  private click(at: Spot, button: string, time: number): void {
    // No finger hits the same place twice, but only then is it a double click.
    const again = !this.phone && button === 'left' && time - this.lastTime < 400 && far(at, this.last) < 24;
    const to = again ? this.last : at;
    this.last = to;
    this.lastTime = time;
    this.touch(to, true, button);
    this.touch(to, false, button);
  }

  touch(at: Spot, down: boolean, button: string = 'left'): void {
    const p = this.part(at);
    this.act({ a: 'touch', x: p.x, y: p.y, button: button, down: down });
  }

  go(at: Spot): void {
    const p = this.part(at);
    this.act({ a: 'go', x: p.x, y: p.y });
  }

  private pull(by: Spot): void {
    if (this.wide > 0 && this.high > 0) {
      const p = this.part(this.first);
      this.act({ a: 'pull', x: p.x, y: p.y, dx: by.x / this.wide, dy: by.y / this.high });
    }
  }

  /** How fast it goes, without the trembling of a finger. */
  private quick(by: Spot, time: number): void {
    const took = Math.max(time - this.moved, 1) / 1000;
    this.moved = time;
    this.speed = { x: this.speed.x * 0.6 + by.x / took * 0.4, y: this.speed.y * 0.6 + by.y / took * 0.4 };
  }

  /** What was pulled goes on for a while, as everywhere on a phone. */
  private fly(): void {
    if (Math.hypot(this.speed.x, this.speed.y) < 80) {
      return;
    }
    let then = Date.now();
    this.flight = setInterval(() => {
      const now = Date.now();
      const took = Math.min(now - then, 50);
      then = now;
      this.pull({ x: this.speed.x * took / 1000, y: this.speed.y * took / 1000 });
      const k = Math.pow(0.998, took);
      this.speed = { x: this.speed.x * k, y: this.speed.y * k };
      if (Math.hypot(this.speed.x, this.speed.y) < 15 || !this.used) {
        this.stay();
      }
    }, 16);
  }

  /** Nothing flies on, and nobody waits for a finger. */
  stay(): void {
    clearInterval(this.flight);
    clearTimeout(this.rest);
  }
}
