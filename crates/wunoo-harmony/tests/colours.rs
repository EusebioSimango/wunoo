//! The app reads its colours from files of its own, and they are to be those of all apps.
//! `WUNOO_WRITE=1 cargo test -p wunoo-harmony --test colours` writes them.

use std::path::Path;

use serde_json::json;
use wunoo_core::colours::all;

#[test]
fn the_app_has_the_colours_of_all_apps() {
    for (folder, dark) in [("base", false), ("dark", true)] {
        let c = all(None, None, dark);
        let list = [
            ("ground", c.ground_here), ("surface", c.surface), ("raised", c.raised), ("ink", c.ink), ("muted", c.muted), ("danger", c.danger),
            ("here", c.here), ("on_here", c.on_here), ("here_words", c.here_words), ("there", c.idle), ("on_there", c.on_idle),
        ];
        let list = list.map(|(name, v)| json!({ "name": name, "value": format!("#{v:06X}") }));
        let now = serde_json::to_string_pretty(&json!({ "color": list })).unwrap() + "\n";
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../apps/harmony/entry/src/main/resources/{folder}/element/color.json"));
        if std::env::var_os("WUNOO_WRITE").is_some() {
            std::fs::write(&file, &now).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), now, "{}", file.display());
    }
}
