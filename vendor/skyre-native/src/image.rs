use crate::Result;
use disarm64::{decoder, InsnDisplay};
use goblin::mach::{load_command::*, Mach, MachO};
use scroll::{Pread, LE};
use serde_json::{json, Value};
use std::collections::BTreeMap;

mod slots;

const ARM64: u32 = 0x0100000c;
const PAGE: usize = 24;

pub struct Image<'a> {
    pub text: &'a [u8],
    pub base: u64,
    pub offset: u64,
    pub starts: Vec<u64>,
    pub names: BTreeMap<u64, &'a str>,
    pub ends: BTreeMap<u64, u64>,
    pub imports: BTreeMap<u64, &'a str>,
    /// Relocation-backed pointer slots: slot address -> local text target.
    pub slots: BTreeMap<u64, u64>,
    pub literals: Vec<(u64, &'a [u8])>,
    pub entry: u64,
    pub arch: &'static str,
}

fn span(bytes: &[u8], off: u32, size: u32) -> Result<&[u8]> {
    bytes
        .get(off as usize..)
        .and_then(|s| s.get(..size as usize))
        .ok_or_else(|| "invalid file range".into())
}

fn read_starts(mut data: &[u8], mut addr: u64) -> Result<Vec<u64>> {
    let mut out = Vec::new();
    while !data.is_empty() {
        let mut delta = 0u64;
        for shift in (0..=63).step_by(7) {
            let (&b, tail) = data.split_first().ok_or("truncated function start")?;
            data = tail;
            if shift == 63 && b > 1 {
                return Err("invalid function start".into());
            }
            delta |= u64::from(b & 127) << shift;
            if b < 128 {
                break;
            }
        }
        if delta == 0 {
            break;
        }
        addr = addr.checked_add(delta).ok_or("function address overflow")?;
        out.push(addr);
    }
    Ok(out)
}

impl<'a> Image<'a> {
    /// Function start containing a code address. Data addresses and gaps
    /// between extents do not resolve.
    pub fn containing(&self, addr: u64) -> Option<u64> {
        let (&start, &end) = self.ends.range(..=addr).next_back()?;
        (addr < end).then_some(start)
    }

    pub fn parse(file: &'a [u8]) -> Result<Self> {
        if file.starts_with(b"\x7fELF") {
            return crate::elf::parse(file);
        }
        let (m, bytes, slice_offset) = match Mach::parse(file)? {
            Mach::Binary(m) => (m, file, 0),
            Mach::Fat(f) => {
                let arches = f.arches()?;
                let a = arches
                    .iter()
                    .find(|a| a.cputype == ARM64)
                    .or_else(|| arches.iter().find(|a| a.cputype == 0x01000007))
                    .ok_or("no supported 64-bit slice")?;
                let slice = span(file, a.offset, a.size)?;
                (MachO::parse(slice, 0)?, slice, u64::from(a.offset))
            }
        };
        let arm = m.header.cputype == ARM64;
        if (!arm && m.header.cputype != 0x01000007) || !m.little_endian || !m.is_64 {
            return Err("expected little-endian arm64 or x86-64 Mach-O".into());
        }
        let seg = m
            .segments
            .iter()
            .find(|s| s.name().ok() == Some("__TEXT"))
            .ok_or("missing __TEXT")?;
        let (sec, text) = seg
            .sections()?
            .into_iter()
            .find(|(s, _)| s.name().ok() == Some("__text"))
            .ok_or("missing __text")?;
        let end = sec
            .addr
            .checked_add(sec.size)
            .ok_or("invalid section extent")?;
        if text.len() as u64 != sec.size || (arm && (sec.size % 4 != 0 || sec.addr % 4 != 0)) {
            return Err("invalid text section".into());
        }
        let mut literals = Vec::new();
        let mut go = Vec::new();
        for section in m.segments.sections().flatten() {
            let (s, data) = section?;
            if s.name().ok() == Some("__gopclntab") {
                go = crate::language::go_functions(data, sec.addr)?;
            }
            if s.flags & 255 == 2
                || (s.name().ok() == Some("__const")
                    && matches!(s.segname().ok(), Some("__TEXT" | "__DATA_CONST")))
            {
                literals.push((s.addr, data));
            }
        }
        let mut imports = BTreeMap::new();
        let mut starts = Vec::new();
        let mut names = BTreeMap::new();
        for sym in m.symbols() {
            let (name, n) = sym?;
            if n.get_type() == 0xe && n.n_type & 0xe0 == 0 {
                names.insert(n.n_value, name);
            }
        }
        let indirect = m.load_commands.iter().find_map(|c| match &c.command {
            CommandVariant::Dysymtab(d) => Some(d),
            _ => None,
        });
        for c in &m.load_commands {
            match &c.command {
                CommandVariant::FunctionStarts(d) => {
                    starts = read_starts(span(bytes, d.dataoff, d.datasize)?, seg.vmaddr)?
                }
                CommandVariant::DataInCode(d) if d.datasize != 0 => {
                    return Err("inline data-in-code ranges not supported".into())
                }
                CommandVariant::Segment64(s) if indirect.is_some() && m.symbols.is_some() => {
                    let d = indirect.unwrap();
                    let table = span(
                        bytes,
                        d.indirectsymoff,
                        d.nindirectsyms
                            .checked_mul(4)
                            .ok_or("invalid indirect symbols")?,
                    )?;
                    let cmd = bytes
                        .get(c.offset..)
                        .and_then(|b| b.get(..s.cmdsize as usize))
                        .ok_or("invalid segment")?;
                    for i in 0..s.nsects as usize {
                        let stub: Section64 =
                            cmd.pread_with(SIZEOF_SEGMENT_COMMAND_64 + i * SIZEOF_SECTION_64, LE)?;
                        let kind = stub.flags & 255;
                        if !matches!(kind, 6 | 7 | 8) {
                            continue;
                        }
                        let stride = if kind == 8 {
                            u64::from(stub.reserved2)
                        } else {
                            8
                        };
                        if stride == 0 || stub.size % stride != 0 {
                            return Err("invalid stub stride".into());
                        }
                        for j in 0..stub.size / stride {
                            let idx: u32 =
                                table.pread_with((stub.reserved1 as usize + j as usize) * 4, LE)?;
                            if idx & 0xc0000000 == 0 {
                                let (name, _) = m.symbols.as_ref().unwrap().get(idx as usize)?;
                                let at = stub
                                    .addr
                                    .checked_add(j * stride)
                                    .ok_or("invalid stub address")?;
                                if kind == 8 {
                                    names.insert(at, name);
                                }
                                imports.insert(at, name);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if !(sec.addr..end).contains(&m.entry) || (arm && m.entry % 4 != 0) {
            return Err("no aligned entry point in __text".into());
        }
        let mut slots = slots::mach(&m, bytes, &mut imports)?;
        for (a, _, n) in go {
            starts.push(a);
            names.insert(a, n);
        }
        starts.sort_unstable();
        starts.dedup();
        starts.retain(|a| (sec.addr..end).contains(a));
        if arm && starts.iter().any(|a| a % 4 != 0) {
            return Err("unaligned function start".into());
        }
        let ends: BTreeMap<_, _> = starts
            .iter()
            .copied()
            .zip(starts.iter().copied().skip(1).chain([end]))
            .collect();
        slots.retain(|_, target| ends.contains_key(target) && (!arm || *target % 4 == 0));
        Ok(Self {
            text,
            base: sec.addr,
            offset: slice_offset + u64::from(sec.offset),
            starts,
            names,
            ends,
            imports,
            slots,
            literals,
            entry: m.entry,
            arch: if !arm {
                "x86_64"
            } else if m.header.cpusubtype & 0xffffff == 2 {
                "arm64e"
            } else {
                "arm64"
            },
        })
    }

    pub fn page(&self, start: u64) -> Value {
        let index = self.starts.partition_point(|a| *a <= start);
        let end = self
            .starts
            .get(index)
            .copied()
            .unwrap_or(self.base + self.text.len() as u64);
        let lo = (start - self.base) as usize;
        let bytes = &self.text[lo..(end - self.base) as usize];
        let mut rows = Vec::new();
        for (i, b) in bytes.chunks_exact(4).take(PAGE).enumerate() {
            let pc = start + (i * 4) as u64;
            let word = u32::from_le_bytes(b.try_into().unwrap());
            let mut row = json!({"at":hex(pc),"word":format!("{word:08x}"),"asm":decoder::decode(word).map(|op|op.display_at(pc).to_string())});
            if let Some(target) = branch(word, pc) {
                row["target"] = json!(hex(target));
                if let Some(name) = self.names.get(&target) {
                    row["symbol"] = json!(name);
                }
                row["can_follow"] =
                    json!(target >= self.base && target - self.base < self.text.len() as u64);
            }
            rows.push(row);
        }
        let next = start + (rows.len() * 4) as u64;
        let function = index.checked_sub(1).map(|i| self.starts[i]);
        json!({"start":hex(start),"file_offset":self.offset + lo as u64,"function_start":function.map(hex),
            "symbol":function.and_then(|a|self.names.get(&a)),"rows":rows,"next":(next < end).then(||hex(next))})
    }
}

pub fn hex(a: u64) -> String {
    format!("0x{a:x}")
}

pub fn branch(w: u32, pc: u64) -> Option<u64> {
    let (bits, n) = if w & 0x7c000000 == 0x14000000 {
        (w & 0x03ffffff, 26)
    } else if w & 0xff000010 == 0x54000000 || w & 0x7e000000 == 0x34000000 {
        ((w >> 5) & 0x7ffff, 19)
    } else if w & 0x7e000000 == 0x36000000 {
        ((w >> 5) & 0x3fff, 14)
    } else {
        return None;
    };
    let delta = ((bits << (32 - n)) as i32 >> (32 - n)) as i64 * 4;
    pc.checked_add_signed(delta)
}
