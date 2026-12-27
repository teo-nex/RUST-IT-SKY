use crate::image::{branch, Image};
use disarm64::{decoder, InsnDisplay};
use iced_x86::{Decoder, DecoderOptions, FastFormatter, FlowControl, OpKind};

mod cues;
pub use cues::{cue_priority, CUE_CALL, CUE_TAIL, CUE_UNUSED};

#[derive(Clone, Copy)]
pub struct Edge {
    pub kind: &'static str,
    pub target: Option<u64>,
}

pub struct Row {
    pub at: u64,
    pub len: usize,
    pub asm: String,
    pub edge: Option<Edge>,
    pub reference: Option<u64>,
}

pub fn adr(w: u32, pc: u64) -> Option<u64> {
    if w & 0x1f000000 != 0x10000000 {
        return None;
    }
    let imm = (((w >> 5) & 0x7ffff) << 2) | (w >> 29 & 3);
    let signed = ((imm << 11) as i32 >> 11) as i64;
    if w >> 31 != 0 {
        (pc & !4095).checked_add_signed(signed << 12)
    } else {
        pc.checked_add_signed(signed)
    }
}

impl Image<'_> {
    pub fn walk(&self, start: u64, render: bool, mut visit: impl FnMut(Row)) {
        let bytes =
            &self.text[(start - self.base) as usize..(self.ends[&start] - self.base) as usize];
        if self.arch == "x86_64" {
            let mut fmt = render.then(FastFormatter::new);
            for op in Decoder::with_ip(64, bytes, start, DecoderOptions::NONE) {
                let rel = op
                    .is_ip_rel_memory_operand()
                    .then(|| op.ip_rel_memory_address());
                let flow = op.flow_control();
                let edge = match flow {
                    FlowControl::Call
                    | FlowControl::ConditionalBranch
                    | FlowControl::UnconditionalBranch => Some(Edge {
                        kind: if flow == FlowControl::Call {
                            "call"
                        } else {
                            "branch"
                        },
                        target: matches!(
                            op.op0_kind(),
                            OpKind::NearBranch64 | OpKind::NearBranch32 | OpKind::NearBranch16
                        )
                        .then(|| op.near_branch_target()),
                    }),
                    FlowControl::IndirectCall | FlowControl::IndirectBranch => Some(Edge {
                        kind: if flow == FlowControl::IndirectCall {
                            "indirect-call"
                        } else {
                            "indirect-branch"
                        },
                        target: rel.and_then(|a| self.indirect_slot(a)),
                    }),
                    _ => None,
                };
                let mut asm = String::new();
                if let Some(f) = &mut fmt {
                    f.format(&op, &mut asm);
                }
                let reference = rel.or_else(|| {
                    (0..op.op_count())
                        .find(|&i| {
                            matches!(
                                op.op_kind(i),
                                OpKind::Immediate32 | OpKind::Immediate64 | OpKind::Immediate32to64
                            )
                        })
                        .map(|i| op.immediate(i))
                });
                visit(Row {
                    at: op.ip(),
                    len: op.len(),
                    asm,
                    edge,
                    reference,
                });
            }
        } else {
            let mut loaded: Option<(u32, u64)> = None;
            let mut prev = None;
            for (i, b) in bytes.chunks_exact(4).enumerate() {
                let at = start + (4 * i) as u64;
                let w = u32::from_le_bytes(b.try_into().unwrap());
                let target = branch(w, at);
                let edge = if target.is_some() {
                    Some(Edge {
                        kind: if w >> 26 == 0x25 { "call" } else { "branch" },
                        target,
                    })
                } else if matches!(w & 0xfffffc1f, 0xd63f0000 | 0xd61f0000) {
                    Some(Edge {
                        kind: if w & 0x00200000 != 0 {
                            "indirect-call"
                        } else {
                            "indirect-branch"
                        },
                        target: loaded
                            .filter(|(reg, _)| *reg == (w >> 5 & 31))
                            .map(|(_, v)| v),
                    })
                } else {
                    None
                };
                let a = adr(w, at);
                let reference = if w & 0xff800000 == 0x91000000 {
                    prev.filter(|(r, _)| *r == (w >> 5 & 31))
                        .and_then(|(_, v): (_, u64)| {
                            v.checked_add(u64::from((w >> 10) & 4095) << (12 * ((w >> 22) & 1)))
                        })
                } else if w & 0xffc00000 == 0xf9400000 {
                    prev.filter(|(r, _)| *r == (w >> 5 & 31))
                        .and_then(|(_, v)| v.checked_add(u64::from((w >> 10) & 4095) * 8))
                } else if w >> 31 == 0 {
                    a
                } else {
                    None
                };
                loaded = reference
                    .filter(|_| w & 0xffc00000 == 0xf9400000)
                    .and_then(|slot| self.indirect_slot(slot))
                    .map(|v| (w & 31, v));
                prev = a.filter(|_| w >> 31 != 0).map(|v| (w & 31, v));
                let asm = if render {
                    decoder::decode(w)
                        .map(|op| op.display_at(at).to_string())
                        .unwrap_or_else(|| format!(".word {w:#010x}"))
                } else {
                    String::new()
                };
                visit(Row {
                    at,
                    len: 4,
                    asm,
                    edge,
                    reference,
                });
            }
        }
    }

    fn data_at(&self, addr: u64) -> Option<&[u8]> {
        self.literals
            .iter()
            .find_map(|(base, data)| data.get(usize::try_from(addr.checked_sub(*base)?).ok()?..))
    }
    /// Read exactly `len` bytes from a read-only literal section. A pointer
    /// that crosses a section boundary or enters writable data is rejected.
    fn read_only(&self, addr: u64, len: usize) -> Option<&[u8]> {
        self.data_at(addr)?.get(..len)
    }
    /// A slot is indirect only when a relocation or import names it. Reading
    /// an arbitrary 8-byte value would turn data into a false code edge.
    fn indirect_slot(&self, slot: u64) -> Option<u64> {
        if self.imports.contains_key(&slot) {
            Some(slot)
        } else {
            self.slots.get(&slot).copied()
        }
    }
    pub fn slice_literal(&self, slot: u64) -> Option<(&str, usize)> {
        let header = self.read_only(slot, 16)?;
        let ptr = u64::from_le_bytes(header[..8].try_into().ok()?);
        let n = usize::try_from(u64::from_le_bytes(header[8..].try_into().ok()?)).ok()?;
        if !(1..=512).contains(&n) {
            return None;
        }
        let s = std::str::from_utf8(self.read_only(ptr, n)?).ok()?;
        s.chars()
            .all(|c| !c.is_control() || c.is_ascii_whitespace())
            .then_some((s, n))
    }
    pub fn literal(&self, addr: u64) -> Option<&str> {
        self.literals.iter().find_map(|(base, data)| {
            let bytes = data.get(addr.checked_sub(*base)? as usize..)?;
            let n = bytes.iter().take(512).position(|&b| b == 0)?;
            let s = std::str::from_utf8(&bytes[..n]).ok()?;
            (!s.is_empty()
                && s.chars()
                    .all(|c| !c.is_control() || c.is_ascii_whitespace()))
            .then_some(s)
        })
    }
}
