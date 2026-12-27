use crate::{image::Image, Result};
use gimli::{BaseAddresses, CieOrFde, EhFrame, LittleEndian, UnwindSection};
use goblin::elf::{reloc::Reloc, Elf, SectionHeader};
use iced_x86::{Decoder, DecoderOptions, Mnemonic};
use std::collections::BTreeMap;

fn section<'a>(file: &'a [u8], s: &SectionHeader) -> Result<&'a [u8]> {
    file.get(s.sh_offset as usize..)
        .and_then(|b| b.get(..s.sh_size as usize))
        .ok_or_else(|| "invalid ELF section extent".into())
}

fn read_slot(file: &[u8], elf: &Elf<'_>, slot: u64) -> Option<u64> {
    let section = elf.section_headers.iter().find(|s| {
        s.sh_addr <= slot
            && slot
                .checked_add(8)
                .is_some_and(|end| end <= s.sh_addr.checked_add(s.sh_size).unwrap_or(0))
    })?;
    let offset = section
        .sh_offset
        .checked_add(slot.checked_sub(section.sh_addr)?)?;
    let bytes = file.get(usize::try_from(offset).ok()?..)?.get(..8)?;
    Some(u64::from_le_bytes(bytes.try_into().ok()?))
}

/// Record one relocation. Only absolute, fully resolved slots are trusted:
/// an undefined symbol becomes a named import, a defined one must land in
/// text, and relative relocations use their addend or linked-in value.
fn apply<'a>(
    elf: &Elf<'a>,
    file: &[u8],
    reloc: &Reloc,
    dynamic: bool,
    imports: &mut BTreeMap<u64, &'a str>,
    slots: &mut BTreeMap<u64, u64>,
) {
    let symbol = if reloc.r_sym == 0 {
        None
    } else if dynamic {
        elf.dynsyms
            .get(reloc.r_sym)
            .map(|s| (s, elf.dynstrtab.get_at(s.st_name)))
    } else {
        elf.syms
            .get(reloc.r_sym)
            .map(|s| (s, elf.strtab.get_at(s.st_name)))
    };
    if let Some((symbol, name)) = symbol {
        if symbol.st_shndx == 0 {
            if let Some(name) = name.filter(|n| !n.is_empty()) {
                imports.entry(reloc.r_offset).or_insert(name);
            }
            return;
        }
        let target = match reloc.r_addend {
            Some(addend) => symbol.st_value.checked_add_signed(addend),
            None => read_slot(file, elf, reloc.r_offset),
        };
        if let Some(target) = target {
            slots.insert(reloc.r_offset, target);
        }
    } else if let Some(target) = reloc
        .r_addend
        .map(|addend| addend as u64)
        .or_else(|| read_slot(file, elf, reloc.r_offset))
    {
        slots.insert(reloc.r_offset, target);
    }
}

pub fn parse(file: &[u8]) -> Result<Image<'_>> {
    let elf = Elf::parse(file)?;
    let arch = match (elf.is_64, elf.little_endian, elf.header.e_machine) {
        (true, true, 62) => "x86_64",
        (true, true, 183) => "arm64",
        _ => return Err("unsupported ELF instruction set".into()),
    };
    let named = |n: &str| {
        elf.section_headers
            .iter()
            .find(|s| elf.shdr_strtab.get_at(s.sh_name) == Some(n))
    };
    let sec = named(".text").ok_or("no ELF .text section")?;
    let text = section(file, sec)?;
    let limit = sec
        .sh_addr
        .checked_add(sec.sh_size)
        .ok_or("invalid text extent")?;
    let mut names = BTreeMap::new();
    let mut ends = BTreeMap::new();
    for (syms, strs) in [(&elf.syms, &elf.strtab), (&elf.dynsyms, &elf.dynstrtab)] {
        for s in syms.iter().filter(|s| s.is_function() && s.st_shndx != 0) {
            if let Some(name) = strs.get_at(s.st_name) {
                names.insert(s.st_value, name);
            }
            if s.st_size != 0 {
                ends.insert(
                    s.st_value,
                    s.st_value
                        .checked_add(s.st_size)
                        .ok_or("invalid symbol extent")?,
                );
            }
        }
    }
    if let Some(s) = named(".eh_frame") {
        let bases = BaseAddresses::default()
            .set_eh_frame(s.sh_addr)
            .set_text(sec.sh_addr);
        let eh = EhFrame::new(section(file, s)?, LittleEndian);
        let mut entries = eh.entries(&bases);
        while let Some(entry) = entries.next()? {
            if let CieOrFde::Fde(partial) = entry {
                let f = partial.parse(EhFrame::cie_from_offset)?;
                ends.entry(f.initial_address()).or_insert(
                    f.initial_address()
                        .checked_add(f.len())
                        .ok_or("invalid unwind range")?,
                );
            }
        }
    }
    if let Some(s) = named(".gopclntab") {
        for (a, b, n) in crate::language::go_functions(section(file, s)?, sec.sh_addr)? {
            names.insert(a, n);
            ends.insert(a, b);
        }
    }
    ends.retain(|&a, b| {
        a >= sec.sh_addr && a < *b && *b <= limit && (arch != "arm64" || (a | *b) % 4 == 0)
    });
    let mut imports = BTreeMap::new();
    let mut slots = BTreeMap::new();
    for r in elf
        .pltrelocs
        .iter()
        .chain(elf.dynrelas.iter())
        .chain(elf.dynrels.iter())
    {
        apply(&elf, file, &r, true, &mut imports, &mut slots);
    }
    let dynsym = elf
        .section_headers
        .iter()
        .position(|s| elf.shdr_strtab.get_at(s.sh_name) == Some(".dynsym"));
    for (index, relocs) in &elf.shdr_relocs {
        let dynamic = elf
            .section_headers
            .get(*index)
            .is_some_and(|section| Some(section.sh_link as usize) == dynsym);
        for r in relocs.iter() {
            apply(&elf, file, &r, dynamic, &mut imports, &mut slots);
        }
    }
    for s in elf.section_headers.iter().filter(|s| {
        matches!(
            elf.shdr_strtab.get_at(s.sh_name),
            Some(".plt" | ".plt.sec" | ".plt.got")
        )
    }) {
        let bytes = section(file, s)?;
        let stride = if arch == "arm64" || s.sh_entsize == 0 {
            16
        } else {
            s.sh_entsize as usize
        };
        for (i, stub) in bytes.chunks_exact(stride).enumerate() {
            let pc = s
                .sh_addr
                .checked_add((i * stride) as u64)
                .ok_or("invalid PLT address")?;
            let slot = if arch == "x86_64" {
                Decoder::with_ip(64, stub, pc, DecoderOptions::NONE)
                    .into_iter()
                    .find(|op| op.mnemonic() == Mnemonic::Jmp && op.is_ip_rel_memory_operand())
                    .map(|op| op.ip_rel_memory_address())
            } else {
                let a = u32::from_le_bytes(stub[..4].try_into()?);
                let b = u32::from_le_bytes(stub[4..8].try_into()?);
                crate::decode::adr(a, pc)
                    .filter(|_| a & 0x9f00001f == 0x90000010 && b & 0xffc003ff == 0xf9400211)
                    .and_then(|base| base.checked_add(u64::from((b >> 10) & 4095) * 8))
            };
            if let Some(name) = slot.and_then(|slot| imports.get(&slot)).copied() {
                imports.insert(pc, name);
            }
        }
    }
    let mut literals = Vec::new();
    for s in &elf.section_headers {
        if elf
            .shdr_strtab
            .get_at(s.sh_name)
            .is_some_and(|n| n == ".rodata" || n.starts_with(".rodata."))
        {
            literals.push((s.sh_addr, section(file, s)?));
        }
    }
    slots.retain(|_, target| ends.contains_key(target) && (arch != "arm64" || *target % 4 == 0));
    Ok(Image {
        text,
        base: sec.sh_addr,
        offset: sec.sh_offset,
        starts: ends.keys().copied().collect(),
        ends,
        names,
        imports,
        slots,
        literals,
        entry: elf.entry,
        arch,
    })
}
