/** `config` is JSON, and so is all that `on` hears. */
export const start: (config: string, on: (said: string) => void) => void;
/** One of the questions in crates/wunoo-harmony/src/lib.rs, and its answer. */
export const ask: (what: string) => string;
export const stop: () => void;
