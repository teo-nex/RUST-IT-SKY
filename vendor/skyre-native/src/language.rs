use std::convert::{TryFrom, TryInto};
use std::io;

use symbolic_common::{Language, Name};
use symbolic_demangle::{Demangle, DemangleOptions};

/// Demangle a Rust or Swift symbol, leaving other names unchanged.
pub fn demangle(name: &str) -> String {
    if let Ok(rust) = rustc_demangle::try_demangle(name) {
        return format!("{rust:#}");
    }

    let symbol = Name::from(name);
    if symbol.detect_language() == Language::Swift {
        if let Some(swift) = symbol.demangle(DemangleOptions::complete()) {
            return swift;
        }
    }
    name.to_owned()
}

const GO_118_MAGIC: u32 = 0xffff_fff0;
const GO_120_MAGIC: u32 = 0xffff_fff1;
const HEADER_SIZE: usize = 8 + 8 * 8;
const FUNCTAB_ENTRY_SIZE: usize = 8;
const FUNCTAB_SENTINEL_SIZE: usize = 4;

/// Read Go 1.18/1.19 or Go 1.20-format pclntab function ranges and names.
///
/// Each range is `[start, end)`; `text_base` is the caller's text address, not
/// the potentially unrelocated text address stored in the header.
pub fn go_functions(table: &[u8], text_base: u64) -> crate::Result<Vec<(u64, u64, &str)>> {
    Ok(decode_go_functions(table, text_base)?)
}

fn malformed(reason: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("invalid Go pclntab: {reason}"),
    )
}

fn unsupported(reason: impl std::fmt::Display) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("unsupported Go pclntab format: {reason}"),
    )
}

fn read_bytes<const N: usize>(bytes: &[u8], offset: usize) -> io::Result<[u8; N]> {
    bytes
        .get(offset..)
        .and_then(|tail| tail.get(..N))
        .and_then(|field| field.try_into().ok())
        .ok_or_else(|| malformed("truncated field"))
}

fn read_u32(bytes: &[u8], offset: usize) -> io::Result<u32> {
    Ok(u32::from_le_bytes(read_bytes(bytes, offset)?))
}

fn read_u64(bytes: &[u8], offset: usize) -> io::Result<u64> {
    Ok(u64::from_le_bytes(read_bytes(bytes, offset)?))
}

fn decode_go_functions(table: &[u8], text_base: u64) -> io::Result<Vec<(u64, u64, &str)>> {
    let magic = read_u32(table, 0)?;
    if !matches!(magic, GO_118_MAGIC | GO_120_MAGIC) {
        if matches!(magic.swap_bytes(), GO_118_MAGIC | GO_120_MAGIC) {
            return Err(unsupported("big-endian encoding; expected little-endian"));
        }
        return Err(unsupported(format_args!(
            "magic {magic:#010x}; expected Go 1.18/1.19 or Go 1.20+"
        )));
    }

    let [pad1, pad2, quantum, pointer_size] = read_bytes(table, 4)?;
    if pointer_size != 8 {
        return Err(unsupported(format_args!(
            "pointer size {pointer_size}; expected 8 (64-bit)"
        )));
    }
    if pad1 != 0 || pad2 != 0 || !matches!(quantum, 1 | 2 | 4) {
        return Err(malformed("bad header padding or PC quantum"));
    }
    if table.len() < HEADER_SIZE {
        return Err(malformed("truncated header"));
    }

    let nfunc = usize::try_from(read_u64(table, 8)?)
        .map_err(|_| malformed("function count does not fit in usize"))?;
    // The offsets are relative to the beginning of pcHeader. Only funcnametab
    // and pcln are used below, but all five offsets delimit disjoint sections.
    let mut offsets = [0; 5];
    let mut previous = HEADER_SIZE;
    for (i, offset) in offsets.iter_mut().enumerate() {
        *offset = usize::try_from(read_u64(table, 32 + i * 8)?)
            .map_err(|_| malformed("section offset does not fit in usize"))?;
        if *offset < previous || *offset > table.len() {
            return Err(malformed(
                "section offsets are out of bounds or out of order",
            ));
        }
        previous = *offset;
    }
    let [funcname, cu, _, _, pcln] = offsets;
    let names = &table[funcname..cu];
    let pcln = &table[pcln..];

    // Each entry is (entryOff, funcOff), followed by a lone entryOff sentinel.
    let functab_len = nfunc
        .checked_mul(FUNCTAB_ENTRY_SIZE)
        .and_then(|size| size.checked_add(FUNCTAB_SENTINEL_SIZE))
        .ok_or_else(|| malformed("functab size overflow"))?;
    let functab = pcln
        .get(..functab_len)
        .ok_or_else(|| malformed("truncated functab or missing end sentinel"))?;
    let text_address = |off| {
        text_base
            .checked_add(u64::from(off))
            .ok_or_else(|| malformed("text address overflow"))
    };

    let mut entry = read_u32(functab, 0)?;
    let mut start = text_address(entry)?;
    let mut functions = Vec::new();
    functions
        .try_reserve_exact(nfunc)
        .map_err(|_| malformed("cannot allocate function list"))?;
    for i in 0..nfunc {
        let slot = i * FUNCTAB_ENTRY_SIZE;
        let next_entry = read_u32(functab, slot + FUNCTAB_ENTRY_SIZE)?;
        if next_entry <= entry {
            return Err(malformed(
                "function text offsets are not strictly increasing",
            ));
        }
        let end = text_address(next_entry)?;

        // funcOff is relative to pcln, not to pcHeader. _func begins with
        // entryOff (uint32) and nameOff (int32, relative to funcnametab).
        let func_off = usize::try_from(read_u32(functab, slot + 4)?)
            .map_err(|_| malformed("_func offset does not fit in usize"))?;
        let func = pcln
            .get(func_off..)
            .filter(|_| func_off >= functab_len)
            .ok_or_else(|| malformed("_func offset out of bounds"))?;
        if read_u32(func, 0)? != entry {
            return Err(malformed("_func entry offset does not match functab"));
        }
        let name_off = usize::try_from(i32::from_le_bytes(read_bytes(func, 4)?))
            .map_err(|_| malformed("invalid _func name offset"))?;
        let name_tail = names
            .get(name_off..)
            .filter(|tail| !tail.is_empty())
            .ok_or_else(|| malformed("_func name offset out of bounds"))?;
        let name_len = name_tail
            .iter()
            .position(|&byte| byte == 0)
            .ok_or_else(|| malformed("unterminated function name"))?;
        if name_len == 0 {
            return Err(malformed("empty function name"));
        }
        let name = std::str::from_utf8(&name_tail[..name_len])
            .map_err(|_| malformed("function name is not UTF-8"))?;
        functions.push((start, end, name));
        entry = next_entry;
        start = end;
    }
    Ok(functions)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: usize = HEADER_SIZE;
    const CU: usize = NAMES + 16;
    const PCLN: usize = 96;

    fn put_u32(table: &mut [u8], offset: usize, value: u32) {
        table[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn put_u64(table: &mut [u8], offset: usize, value: u64) {
        table[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    fn fixture(magic: u32) -> Vec<u8> {
        let mut table = vec![0; PCLN + 40];
        put_u32(&mut table, 0, magic);
        table[6..8].copy_from_slice(&[1, 8]);
        put_u64(&mut table, 8, 2);
        put_u64(&mut table, 24, 0x8000); // Deliberately not the supplied text base.
        for (i, offset) in [NAMES, CU, CU + 2, CU + 4, PCLN].iter().enumerate() {
            put_u64(&mut table, 32 + i * 8, *offset as u64);
        }
        table[NAMES..CU].copy_from_slice(b"pkg.one\0pkg.two\0");
        for (i, value) in [0x10, 24, 0x2c, 32, 0x40, 0, 0x10, 0, 0x2c, 8]
            .iter()
            .enumerate()
        {
            put_u32(&mut table, PCLN + i * 4, *value);
        }
        table
    }

    #[test]
    fn demangles_rust_and_swift_and_preserves_plain_names() {
        assert_eq!(demangle("_ZN4test4main17h0123456789abcdefE"), "test::main");
        assert!(demangle("$s4main3fooyyF").starts_with("main.foo("));
        assert_eq!(demangle("plain_symbol"), "plain_symbol");
    }

    #[test]
    fn parses_both_versions_with_borrowed_names_and_sentinel_end() {
        for &magic in &[GO_118_MAGIC, GO_120_MAGIC] {
            let table = fixture(magic);
            let functions = go_functions(&table, 0x1000).unwrap();
            assert_eq!(
                functions,
                [(0x1010, 0x102c, "pkg.one"), (0x102c, 0x1040, "pkg.two")]
            );
            assert_eq!(functions[0].2.as_ptr(), table[NAMES..].as_ptr());
        }
    }

    #[test]
    fn accepts_empty_functab_with_a_sentinel() {
        let mut table = fixture(GO_120_MAGIC);
        put_u64(&mut table, 8, 0);
        put_u32(&mut table, PCLN, 0);
        table.truncate(PCLN + 4);
        assert!(go_functions(&table, 0).unwrap().is_empty());
    }

    #[test]
    fn distinguishes_unsupported_formats() {
        for &(magic, pointer_size, expected) in &[
            (0xffff_fffa, 8, "magic 0xfffffffa"),
            (GO_120_MAGIC.swap_bytes(), 8, "big-endian"),
            (GO_120_MAGIC, 4, "pointer size 4"),
        ] {
            let mut table = fixture(magic);
            table[7] = pointer_size;
            let err = go_functions(&table, 0).unwrap_err().to_string();
            assert!(
                err.contains("unsupported Go pclntab") && err.contains(expected),
                "{err}"
            );
        }
    }

    #[test]
    fn rejects_truncation_and_overflow() {
        let mut table = fixture(GO_118_MAGIC);
        for len in 0..table.len() {
            assert!(go_functions(&table[..len], 0).is_err(), "length {len}");
        }
        assert!(go_functions(&table, u64::MAX - 0x2c).is_err());
        put_u64(&mut table, 8, u64::MAX);
        assert!(go_functions(&table, 0).is_err());
    }

    #[test]
    fn rejects_bad_section_record_and_text_offsets() {
        for &(offset, value) in &[
            (PCLN + 4, 16),        // _func overlaps the sentinel.
            (PCLN + 12, u32::MAX), // _func is outside pcln.
            (PCLN + 16, 0x2c),     // Sentinel does not advance past the last entry.
            (PCLN + 24, 0),        // _func entryOff disagrees with functab.
            (PCLN + 28, u32::MAX), // Negative name offset.
            (PCLN + 36, 16),       // Name offset points at the next section.
        ] {
            let mut table = fixture(GO_120_MAGIC);
            put_u32(&mut table, offset, value);
            assert!(go_functions(&table, 0).is_err(), "offset {offset}");
        }
        let mut table = fixture(GO_120_MAGIC);
        put_u64(&mut table, 40, (NAMES - 1) as u64);
        assert!(go_functions(&table, 0).is_err());
    }

    #[test]
    fn rejects_bad_names() {
        let mut table = fixture(GO_120_MAGIC);
        table[CU - 1] = b'x'; // Do not let the name run into cutab's zeros.
        assert!(go_functions(&table, 0).is_err());
        table[CU - 1] = 0;
        table[NAMES] = 0xff;
        assert!(go_functions(&table, 0).is_err());
    }
}
