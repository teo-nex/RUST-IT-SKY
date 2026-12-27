use super::{MachO, Result};
use goblin::mach::segment::Section;
use std::collections::BTreeMap;

/// Collect absolute 64-bit relocations that resolve to local code. Symbolic
/// imports are recorded in `imports`; unbacked literal guesses are not.
pub(super) fn mach<'a>(
    image: &MachO<'a>,
    bytes: &'a [u8],
    imports: &mut BTreeMap<u64, &'a str>,
) -> Result<BTreeMap<u64, u64>> {
    let mut slots = BTreeMap::new();
    for (_, relocs, section) in image.relocations()? {
        for reloc in relocs.flatten() {
            if reloc.r_type() != 0 || reloc.r_length() != 3 {
                continue;
            }
            let Some(slot) = section.addr.checked_add_signed(i64::from(reloc.r_address)) else {
                continue;
            };
            let addend = read_u64(bytes, &section, reloc.r_address);
            if reloc.is_extern() {
                let index = reloc.r_symbolnum();
                let Some((name, symbol)) = image
                    .symbols
                    .as_ref()
                    .and_then(|symbols| symbols.get(index).ok())
                else {
                    continue;
                };
                if symbol.n_type & 0xe == 0xe && symbol.n_sect != 0 {
                    if let Some(target) = symbol.n_value.checked_add(addend.unwrap_or(0)) {
                        slots.insert(slot, target);
                    }
                } else if !name.is_empty() {
                    imports.entry(slot).or_insert(name);
                }
            } else if let Some(target) = addend {
                slots.insert(slot, target);
            }
        }
    }
    Ok(slots)
}

fn read_u64(bytes: &[u8], section: &Section, offset: i32) -> Option<u64> {
    let start = (section.offset as usize).checked_add(usize::try_from(offset).ok()?)?;
    let value = bytes.get(start..start.checked_add(8)?)?;
    Some(u64::from_le_bytes(value.try_into().ok()?))
}
