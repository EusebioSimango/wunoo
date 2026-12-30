//! Which of those that Bluetooth knows is the device that is meant. The same on every system.

use wunoo_core::store::InBluetooth;

/// By this a device finds Wunoo on another one.
pub const LINK: u128 = 0x8a6e2c1f_5b0d_4f53_9c67_77756e6f6f01;

/// Each that is not there takes five seconds.
const TRIES: usize = 3;

/// Of a Bluetooth device, in the order the radio wants.
pub type Address = [u8; 6];

/// One that is paired with this computer by Bluetooth. `names` are the one it has given itself, and the one it has here.
#[derive(Debug, Clone, PartialEq)]
pub struct Known {
    pub names: [String; 2],
    pub address: Address,
    pub phone: bool,
}

/// Those that may be meant, the likeliest first: by what it has `told` about itself, or by the name
/// it has in Wunoo. Without any of that, any phone may be the one, unless it is known to be one of
/// the `others`. Whoever it is, it has to show that it is the right one.
pub fn pick(all: &[Known], name: &str, told: Option<&InBluetooth>, others: &[InBluetooth], phone: bool) -> Vec<Address> {
    let called = |k: &Known, name: &str| !name.is_empty() && k.names.iter().any(|n| n.eq_ignore_ascii_case(name));
    let at = |k: &Known, t: &InBluetooth| written(&k.address).eq_ignore_ascii_case(&t.address);
    let likely = |k: &Known| match told {
        Some(t) if at(k, t) => 0,
        Some(t) if called(k, &t.name) => 1,
        _ if called(k, name) => 2,
        None if phone && k.phone && !others.iter().any(|t| at(k, t) || called(k, &t.name)) => 3,
        _ => 9,
    };
    let mut found: Vec<_> = all.iter().map(|k| (likely(k), k.address)).filter(|k| k.0 < 9).collect();
    found.sort();
    found.into_iter().map(|k| k.1).take(TRIES).collect()
}

/// As people read it.
pub fn written(a: &Address) -> String {
    a.iter().rev().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_one_that_is_meant() {
        let one = |name: &str, last, phone| Known {
            names: [name.into(), format!("my {name}")],
            address: [last, 0, 0, 0, 0, 0xa0],
            phone,
        };
        let all = [one("Buds", 1, false), one("Work", 2, false), one("Old name", 3, true), one("Pixel", 4, true)];
        let find = |name, told: Option<(&str, &str)>, phone| {
            let told = told.map(|(name, address)| InBluetooth { name: name.into(), address: address.into() });
            pick(&all, name, told.as_ref(), &[], phone).into_iter().map(|a| a[0]).collect::<Vec<_>>()
        };
        assert_eq!(find("work", None, false), [2]);
        assert_eq!(find("MY WORK", None, false), [2]);
        assert!(find("Other", None, false).is_empty());
        // It may be either of the phones, but rather the one of that name.
        assert_eq!(find("Pixel", None, true), [4, 3]);
        assert_eq!(find("Other", None, true), [3, 4]);
        // It has told.
        assert_eq!(find("Pixel", Some(("Old name", "")), true), [3, 4]);
        assert_eq!(find("Other", Some(("Old name", "")), true), [3]);
        assert!(find("Other", Some(("New name", "")), true).is_empty());
        assert_eq!(find("Other", Some(("New name", "a0:00:00:00:00:02")), false), [2]);
        assert_eq!(pick(&[], "Pixel", None, &[], true), [] as [Address; 0]);
        // Another one has said that it is this one. So nobody has to try it, but for its name.
        let other = [InBluetooth { name: "pixel".into(), address: String::new() }];
        let find = |name| pick(&all, name, None, &other, true).into_iter().map(|a| a[0]).collect::<Vec<_>>();
        assert_eq!((find("Other"), find("Pixel")), (vec![3], vec![4, 3]));
    }
}
