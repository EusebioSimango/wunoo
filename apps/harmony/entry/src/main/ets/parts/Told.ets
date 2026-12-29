// What the core says and is told, see crates/wunoo-harmony and proto.rs in the core.

export interface Peer {
  id: string;
  name: string;
  kind: string;
  os: string;
  /** connected, offline or nearby */
  status: string;
  battery: number | null;
  charging: boolean;
}

export interface Player {
  id: string;
  app: string;
  title: string;
  artist: string;
  playing: boolean;
  can_next: boolean;
  can_previous: boolean;
  /** A picture, as text */
  art: string | null;
}

export interface Handoff {
  id: string;
  url: string;
  title: string;
  from: string;
  waits?: boolean;
}

/** Any message. `t` says which one it is, and so what else is there. */
export interface Msg {
  t: string;
  players?: Player[];
  player?: string;
  action?: string;
  item?: Handoff;
  id?: string;
  ok?: boolean;
  detail?: string;
  on?: boolean;
  text?: string;
  reason?: string;
  percent?: number;
  charging?: boolean;
}

/** Anything that happens. */
export interface Told {
  e: string;
  peers?: Peer[];
  peer?: string;
  name?: string;
  code?: string;
  ok?: boolean;
  reason?: string;
  through?: string;
  msg?: Msg;
  id?: string;
  outgoing?: boolean;
  state?: string;
  title?: string;
  total?: number;
  done?: number;
  saved?: string[];
  error?: string | null;
}

export interface OneFile {
  name: string;
  size: number;
  fd: number;
}

/** Any question. `do` says which one it is. */
export interface Ask {
  do: string;
  peer?: string;
  text?: string;
  matches?: boolean;
  msg?: Msg;
  files?: OneFile[];
  id?: string;
  name?: string;
  item?: Handoff;
  dark?: boolean;
}

export interface Config {
  data_dir: string;
  download_dir: string;
  name: string;
  kind: string;
  os: string;
}
