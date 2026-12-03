// SPDX-License-Identifier: GPL-3.0-or-later
//! Manufacturer names from the IEEE registry of MAC address blocks
//! (MA-L, MA-M and MA-S), built into the app. `packaging/oui/update.sh`
//! refreshes the data before each release; nothing is looked up online.

use std::collections::HashMap;
use std::io::Read;
use std::sync::OnceLock;

use crate::mac::MacAddr;

/// `data/oui.txt.gz`: gzip of sorted lines `PREFIX\tName`, the prefix in hex
/// (6 digits for MA-L, 7 for MA-M, 9 for MA-S).
const DATA: &[u8] = include_bytes!("../data/oui.txt.gz");

/// Prefix lengths in bits, longest first: MA-S, MA-M, MA-L.
const BITS: [u32; 3] = [36, 28, 24];

/// A registry: prefixes of each length and the names they map to.
#[derive(Debug, Default)]
pub struct Table {
    names: Vec<String>,
    /// For each of [`BITS`]: prefix → index into `names`.
    prefixes: [HashMap<u64, u32>; 3],
}

impl Table {
    /// Reads `PREFIX\tName` lines; lines that are not one are skipped.
    /// Names are trimmed with runs of spaces collapsed.
    pub fn parse(text: &str) -> Table {
        let mut t = Table::default();
        let mut index: HashMap<String, u32> = HashMap::new();
        for line in text.lines() {
            let Some((prefix, name)) = line.split_once('\t') else {
                continue;
            };
            let slot = match prefix.len() {
                9 => 0,
                7 => 1,
                6 => 2,
                _ => continue,
            };
            let Ok(key) = u64::from_str_radix(prefix, 16) else {
                continue;
            };
            let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
            if name.is_empty() {
                continue;
            }
            let i = *index.entry(name).or_insert_with_key(|n| {
                t.names.push(n.clone());
                (t.names.len() - 1) as u32
            });
            t.prefixes[slot].insert(key, i);
        }
        t
    }

    /// The organisation for `mac`; the longest matching prefix wins.
    pub fn lookup(&self, mac: MacAddr) -> Option<&str> {
        let n = mac.to_u64();
        BITS.iter()
            .zip(&self.prefixes)
            .find_map(|(bits, map)| map.get(&(n >> (48 - bits))))
            .map(|&i| self.names[i as usize].as_str())
    }

    /// How many prefixes the table has.
    pub fn len(&self) -> usize {
        self.prefixes.iter().map(HashMap::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The built-in registry, unpacked the first time it is needed.
pub fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut text = String::new();
        match flate2::read::GzDecoder::new(DATA).read_to_string(&mut text) {
            Ok(_) => Table::parse(&text),
            Err(_) => Table::default(),
        }
    })
}

/// The organisation the built-in registry has for `mac`.
pub fn lookup(mac: MacAddr) -> Option<&'static str> {
    table().lookup(mac)
}
