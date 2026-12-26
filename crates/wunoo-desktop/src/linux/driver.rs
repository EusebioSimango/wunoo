//! What Wunoo asks of the graphics driver, for itself only.

use std::env;
use std::process::Command;

/// On a Tiger Lake with Mesa 25.2, a picture that was drawn into a texture could lack some dots when that texture was
/// shown. Icons get their colour that way, and had holes in one of three starts. It only happens if the driver keeps
/// such textures compressed, so it is asked not to. Drivers for other chips don't know this word.
const WORD: (&str, &str) = ("INTEL_DEBUG", "noccs");

/// The driver reads it once, when the first window opens. To be called while there is only one thread.
pub fn keep_pictures_whole() {
    if env::var_os(WORD.0).is_none() {
        // SAFETY: there is nobody else yet who could read the environment.
        unsafe { env::set_var(WORD.0, WORD.1) };
    }
}

/// Programs that Wunoo starts decide that for themselves.
pub fn not_for(program: &mut Command) -> &mut Command {
    if env::var_os(WORD.0).is_some_and(|v| v == WORD.1) {
        program.env_remove(WORD.0);
    }
    program
}
