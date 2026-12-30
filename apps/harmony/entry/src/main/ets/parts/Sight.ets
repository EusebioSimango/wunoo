import { say } from './Say';
import { Act, Ask, Msg, Told } from './Told';

/** What the pointer of another device looks like, and the point in it that points. */
export interface Shape {
  png: string;
  width: number;
  height: number;
  x: number;
  y: number;
}

/** What it takes to look at something. */
export interface World {
  ask: (what: Ask) => string | boolean | null;
  send: (peer: string, msg: Msg) => boolean;
  tell: (text: string) => void;
  nameOf: (peer: string) => string;
  /** It is over. */
  gone: () => void;
}

/** The screen of another device, or what its camera sees, for as long as it is looked at. */
@ObservedV2
export class Sight {
  readonly id: string;
  readonly peer: string;
  readonly camera: boolean;
  /** The other device began it. */
  readonly offered: boolean;
  /** Of what there is to see. 0 before the first picture. */
  @Trace width: number = 0;
  @Trace height: number = 0;
  /** Nothing is heard from there, and the picture is old. */
  @Trace quiet: boolean = false;
  /** It is used from here. */
  @Trace used: boolean = false;
  /** It could be, once somebody allows it there. */
  @Trace mayAsk: boolean = false;
  /** It can be heard here, and it is. */
  @Trace canHear: boolean = false;
  @Trace heard: boolean = false;
  @Trace x: number = 0;
  @Trace y: number = 0;
  @Trace shape: Shape | null = null;
  private pointed: number = 0;
  private shapes: Map<number, Shape> = new Map();
  private mayHear: boolean = false;
  private wants: boolean = false;
  private over: boolean = false;
  private patience: number = 0;
  private readonly world: World;

  constructor(world: World, id: string, peer: string, camera: boolean, offered: boolean) {
    this.world = world;
    this.id = id;
    this.peer = peer;
    this.camera = camera;
    this.offered = offered;
  }

  /** `width` and `height`: the dots of this display. */
  begin(width: number, height: number): boolean {
    if (this.world.ask({ do: 'look', peer: this.peer, id: this.id, camera: this.camera, width: width, height: height }) !== true) {
      return false;
    }
    this.patience = setTimeout(() => {
      if (this.width === 0) {
        this.close();
        this.world.tell(say("{} did not answer", this.world.nameOf(this.peer)));
      }
    }, 60000);
    return true;
  }

  close(): void {
    if (this.over) {
      return;
    }
    this.over = true;
    clearTimeout(this.patience);
    this.world.ask({ do: 'close', id: this.id });
    this.world.gone();
  }

  /** Where to show it. Nowhere, if it says nothing. */
  on(surface?: string): void {
    if (!this.over) {
      this.world.ask({ do: 'surface', id: this.id, surface: surface });
    }
  }

  act(what: Act): void {
    if (this.used && !this.quiet) {
      this.world.ask({ do: 'act', id: this.id, act: what });
    }
  }

  askHands(): void {
    this.mayAsk = false;
    this.world.send(this.peer, { t: 'screen_hands_ask', id: this.id });
  }

  hands(on: boolean): void {
    this.world.ask({ do: 'hands', id: this.id, on: on });
    this.used = on;
    this.mayAsk = !on;
  }

  /** It can be heard, too, and maybe it is. `may`: nobody has to allow that there first. */
  sound(may: boolean, on: boolean): void {
    this.canHear = true;
    this.mayHear = may;
    if (!may && !on) {
      this.wants = false;
    }
    this.play(on && this.wants);
  }

  hear(on: boolean): void {
    this.wants = on;
    if (on && !this.mayHear) {
      this.world.tell(say("Now allow it on {}", this.world.nameOf(this.peer)));
    }
    this.world.send(this.peer, { t: 'screen_sound_ask', id: this.id, on: on });
    if (!on) {
      this.play(false);
    }
  }

  private play(on: boolean): void {
    try {
      this.world.ask({ do: 'hear', id: this.id, on: on });
      this.heard = on;
    } catch (e) {
      this.heard = false;
      this.world.tell((e as Error).message);
    }
  }

  told(t: Told): void {
    if (t.over === true) {
      this.close();
      return;
    }
    if (t.problem !== undefined) {
      this.close();
      this.world.tell(t.problem);
      return;
    }
    if (t.width !== undefined && t.height !== undefined) {
      this.width = t.width;
      this.height = t.height;
    }
    this.quiet = t.quiet ?? this.quiet;
    if (t.png !== undefined && t.shape !== undefined && t.size !== undefined && t.hot !== undefined) {
      this.shapes.set(t.shape, { png: t.png, width: t.size[0], height: t.size[1], x: t.hot[0], y: t.hot[1] });
    } else if (t.pointer !== undefined) {
      this.x = t.pointer[0];
      this.y = t.pointer[1];
      this.pointed = t.shape ?? 0;
    } else {
      return;
    }
    // On a busy link the pointer overtakes what it looks like.
    this.shape = this.pointed === 0 ? null : this.shapes.get(this.pointed) ?? this.shape;
  }
}
