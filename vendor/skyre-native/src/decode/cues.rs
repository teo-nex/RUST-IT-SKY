//! Small, conservative return-value-use scan. It decides whether a call's
//! result is immediately compared/branched on, stored/output, otherwise read,
//! or discarded. This ranks relevant callees above fire-and-forget calls.

use iced_x86::{
    Decoder, DecoderOptions, FlowControl, InstructionInfoFactory, Mnemonic, OpAccess, Register,
};

use super::Image;

pub const CUE_UNUSED: &str = "return-unused";
pub const CUE_USED: &str = "return-used";
pub const CUE_OUTPUT: &str = "return-output";
pub const CUE_BRANCH: &str = "return-branch";
pub const CUE_TAIL: &str = "tail";
pub const CUE_CALL: &str = "call";

pub fn cue_priority(cue: &str) -> u8 {
    match cue {
        CUE_TAIL => 4,
        CUE_BRANCH => 3,
        CUE_OUTPUT => 2,
        CUE_USED => 1,
        _ => 0,
    }
}

fn reads(access: OpAccess) -> bool {
    matches!(
        access,
        OpAccess::Read | OpAccess::CondRead | OpAccess::ReadWrite | OpAccess::ReadCondWrite
    )
}

fn writes(access: OpAccess) -> bool {
    matches!(
        access,
        OpAccess::Write | OpAccess::CondWrite | OpAccess::ReadWrite | OpAccess::ReadCondWrite
    )
}

fn is_return_register(register: Register) -> bool {
    matches!(
        register,
        Register::RAX | Register::EAX | Register::AX | Register::AL | Register::AH
    )
}

impl Image<'_> {
    /// Cue for the result of a call ending at `from`. Scans only the next few
    /// instructions inside the containing function and stops at any clobber.
    pub fn return_cue(&self, from: u64, function_end: u64) -> &'static str {
        let end = function_end.min(self.base + self.text.len() as u64);
        if from < self.base || from >= end {
            return CUE_UNUSED;
        }
        if self.arch == "x86_64" {
            self.x86_return_cue(from, end)
        } else {
            self.arm_return_cue(from, end)
        }
    }

    fn x86_return_cue(&self, from: u64, end: u64) -> &'static str {
        let bytes = &self.text[(from - self.base) as usize..(end - self.base) as usize];
        let mut decoder = Decoder::with_ip(64, bytes, from, DecoderOptions::NONE);
        let mut factory = InstructionInfoFactory::new();
        for _ in 0..16 {
            if !decoder.can_decode() {
                break;
            }
            let instruction = decoder.decode();
            if instruction.is_invalid() {
                break;
            }
            let info = factory.info(&instruction);
            for used in info.used_registers() {
                if !is_return_register(used.register()) {
                    continue;
                }
                if reads(used.access()) {
                    if matches!(instruction.mnemonic(), Mnemonic::Cmp | Mnemonic::Test) {
                        return CUE_BRANCH;
                    }
                    if info
                        .used_memory()
                        .iter()
                        .any(|memory| writes(memory.access()))
                    {
                        return CUE_OUTPUT;
                    }
                    return CUE_USED;
                }
                if writes(used.access()) {
                    return CUE_UNUSED;
                }
            }
            if matches!(
                instruction.flow_control(),
                FlowControl::UnconditionalBranch
                    | FlowControl::IndirectBranch
                    | FlowControl::Call
                    | FlowControl::IndirectCall
                    | FlowControl::Return
            ) {
                break;
            }
        }
        CUE_UNUSED
    }

    fn arm_return_cue(&self, from: u64, end: u64) -> &'static str {
        let mut at = from;
        for _ in 0..16 {
            if at + 4 > end {
                break;
            }
            let offset = (at - self.base) as usize;
            let word = u32::from_le_bytes(self.text[offset..offset + 4].try_into().unwrap());
            let rt = word & 31;
            // cbz/cbnz/tbz/tbnz on the return register.
            if matches!(word & 0x7e00_0000, 0x3400_0000 | 0x3600_0000) && rt == 0 {
                return CUE_BRANCH;
            }
            // cmp/tst whose first source is x0/w0.
            if matches!(
                word & 0x7f00_0000,
                0x6b00_0000 | 0x6a00_0000 | 0x7100_0000 | 0x6900_0000 | 0x7200_0000
            ) && rt == 31
                && (word >> 5) & 31 == 0
            {
                return CUE_BRANCH;
            }
            // str/stp of the return register.
            if matches!(word & 0x3f40_0000, 0x3900_0000 | 0x2900_0000) && rt == 0 {
                return CUE_OUTPUT;
            }
            if word >> 26 == 0x25
                || matches!(word & 0xffff_fc1f, 0xd63f_0000 | 0xd61f_0000 | 0xd65f_0000)
            {
                break;
            }
            let rd = word & 31;
            let rn = (word >> 5) & 31;
            let rm = (word >> 16) & 31;
            let load = matches!(word & 0x3f40_0000, 0x3940_0000 | 0x2940_0000)
                || matches!(word & 0x3b00_0000, 0x1800_0000);
            if load && rd == 0 {
                return CUE_UNUSED;
            }
            if rn == 0 || rm == 0 {
                return CUE_USED;
            }
            if rd == 0 {
                return CUE_UNUSED;
            }
            at += 4;
        }
        CUE_UNUSED
    }
}
