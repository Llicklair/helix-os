use super::*;
use alloc::vec::Vec;

const BASE: u64 = 0x4000_0000;

/// A small module, made here: .text (24 bytes, three relocations), .data (16), .bss (32), and
/// four symbols: .data's, `init_module` (defined), and `printk` and `kfree` (asked for).
fn module() -> Vec<u8> {
    let text = [0x90u8; 24];
    let data = [7u8; 16];
    let strtab = b"\0init_module\0printk\0kfree\0";
    let shstrtab = b"\0.text\0.data\0.bss\0.rela.text\0.symtab\0.strtab\0.shstrtab\0";
    let sym = |name: u32, info: u8, shndx: u16, value: u64| {
        let mut e = Vec::new();
        e.extend_from_slice(&name.to_le_bytes());
        e.push(info);
        e.push(0);
        e.extend_from_slice(&shndx.to_le_bytes());
        e.extend_from_slice(&value.to_le_bytes());
        e.extend_from_slice(&0u64.to_le_bytes());
        e
    };
    let mut symtab = Vec::new();
    symtab.extend(sym(0, 0, 0, 0));
    symtab.extend(sym(0, 3, 2, 0)); // 1: .data's section symbol (local)
    symtab.extend(sym(1, 0x12, 1, 0)); // 2: init_module, global function in .text
    symtab.extend(sym(13, 0x10, 0, 0)); // 3: printk, global, undefined
    symtab.extend(sym(20, 0x10, 0, 0)); // 4: kfree, global, undefined
    let rela = |offset: u64, symbol: u64, kind: u32, addend: i64| {
        let mut e = Vec::new();
        e.extend_from_slice(&offset.to_le_bytes());
        e.extend_from_slice(&((symbol << 32) | kind as u64).to_le_bytes());
        e.extend_from_slice(&addend.to_le_bytes());
        e
    };
    let mut relas = Vec::new();
    relas.extend(rela(1, 3, R_X86_64_PLT32, -4));
    relas.extend(rela(8, 1, R_X86_64_32S, 8));
    relas.extend(rela(16, 2, R_X86_64_64, 0));
    // The file: header, then each section's bytes, then the section headers.
    let mut f = vec![0u8; 64];
    let place = |f: &mut Vec<u8>, bytes: &[u8]| {
        while !f.len().is_multiple_of(8) {
            f.push(0);
        }
        let at = f.len() as u64;
        f.extend_from_slice(bytes);
        at
    };
    let o_text = place(&mut f, &text);
    let o_data = place(&mut f, &data);
    let o_rela = place(&mut f, &relas);
    let o_sym = place(&mut f, &symtab);
    let o_str = place(&mut f, strtab);
    let o_shstr = place(&mut f, shstrtab);
    let shoff = place(&mut f, &[]);
    // name, type, flags, offset, size, link, info, align, entsize
    type Header = (u32, u32, u64, u64, u64, u32, u32, u64, u64);
    let headers: [Header; 8] = [
        (0, 0, 0, 0, 0, 0, 0, 0, 0),
        (1, 1, SHF_ALLOC | SHF_EXECINSTR, o_text, 24, 0, 0, 16, 0),
        (7, 1, SHF_ALLOC | 1, o_data, 16, 0, 0, 8, 0),
        (13, SHT_NOBITS, SHF_ALLOC | 1, 0, 32, 0, 0, 8, 0),
        (18, SHT_RELA, 0, o_rela, relas.len() as u64, 5, 1, 8, 24),
        (29, SHT_SYMTAB, 0, o_sym, symtab.len() as u64, 6, 2, 8, 24),
        (37, 3, 0, o_str, strtab.len() as u64, 0, 0, 1, 0),
        (45, 3, 0, o_shstr, shstrtab.len() as u64, 0, 0, 1, 0),
    ];
    for (name, kind, flags, offset, size, link, info, align, entsize) in headers {
        f.extend_from_slice(&name.to_le_bytes());
        f.extend_from_slice(&kind.to_le_bytes());
        f.extend_from_slice(&flags.to_le_bytes());
        f.extend_from_slice(&0u64.to_le_bytes());
        f.extend_from_slice(&offset.to_le_bytes());
        f.extend_from_slice(&size.to_le_bytes());
        f.extend_from_slice(&link.to_le_bytes());
        f.extend_from_slice(&info.to_le_bytes());
        f.extend_from_slice(&align.to_le_bytes());
        f.extend_from_slice(&entsize.to_le_bytes());
    }
    f[..4].copy_from_slice(b"\x7fELF");
    f[4] = 2;
    f[5] = 1;
    f[6] = 1;
    f[16..18].copy_from_slice(&ET_REL.to_le_bytes());
    f[18..20].copy_from_slice(&EM_X86_64.to_le_bytes());
    f[40..48].copy_from_slice(&shoff.to_le_bytes());
    f[52..54].copy_from_slice(&64u16.to_le_bytes());
    f[58..60].copy_from_slice(&64u16.to_le_bytes());
    f[60..62].copy_from_slice(&8u16.to_le_bytes());
    f[62..64].copy_from_slice(&7u16.to_le_bytes());
    f
}

fn word(image: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(image[at..at + 4].try_into().unwrap())
}

#[test]
fn it_reads_the_sections_and_what_the_module_asks_for() {
    let f = module();
    let o = Object::read(&f).unwrap();
    let names: Vec<&str> = o.sections.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["", ".text", ".data", ".bss", ".rela.text", ".symtab", ".strtab", ".shstrtab"]);
    assert_eq!(o.wants(), ["printk", "kfree"]);
}

#[test]
fn the_code_first_then_a_page_then_the_rest() {
    let f = module();
    let o = Object::read(&f).unwrap();
    let l = o.layout(BASE);
    assert_eq!(l.at[1], Some(BASE));
    assert_eq!(l.at[2], Some(BASE + 0x1000));
    assert_eq!(l.at[3], Some(BASE + 0x1010));
    assert_eq!(l.at[4], None, "relocations take no memory");
    assert_eq!((l.code_pages, l.pages), (1, 2));
    assert_eq!(o.address(&l, "init_module"), Some(BASE));
    assert_eq!(o.address(&l, "printk"), None, "asked for, not defined");
}

#[test]
fn each_relocation_as_linux_does_it() {
    let f = module();
    let o = Object::read(&f).unwrap();
    let l = o.layout(BASE);
    let printk = 0x4010_0000;
    let image = o
        .load(&l, |n| match n {
            "printk" => Some(printk),
            "kfree" => Some(printk + 0x100),
            _ => None,
        })
        .unwrap();
    // PLT32 at 1: printk - 4 - where it is.
    assert_eq!(word(&image, 1) as i32 as i64, printk as i64 - 4 - (BASE as i64 + 1));
    // 32S at 8: .data + 8.
    assert_eq!(word(&image, 8) as u64, BASE + 0x1000 + 8);
    // 64 at 16: init_module.
    assert_eq!(u64::from_le_bytes(image[16..24].try_into().unwrap()), BASE);
    // The rest of .text is as it was, and .data has its bytes, .bss its zeros.
    assert_eq!(image[0], 0x90);
    assert_eq!(&image[0x1000..0x1010], &[7u8; 16]);
    assert!(image[0x1010..0x1030].iter().all(|&b| b == 0));
}

#[test]
fn what_is_not_given_is_said_by_name_and_nothing_loads() {
    let f = module();
    let o = Object::read(&f).unwrap();
    let l = o.layout(BASE);
    let r = o.load(&l, |n| (n == "printk").then_some(0x4010_0000));
    assert_eq!(r, Err(Error::Missing(vec!["kfree".into()])));
}

#[test]
fn an_address_out_of_the_lower_2_gib_does_not_fit_a_32s() {
    let f = module();
    let o = Object::read(&f).unwrap();
    let l = o.layout(0x9000_0000);
    let r = o.load(&l, |_| Some(0x9010_0000));
    assert_eq!(r, Err(Error::Overflow(R_X86_64_32S, 8)));
}

#[test]
fn not_a_module() {
    assert!(matches!(Object::read(b"hola"), Err(Error::Bad(_))));
    let mut f = module();
    f[16] = 2; // ET_EXEC
    assert!(matches!(Object::read(&f), Err(Error::Bad(_))));
}

/// A module of Ubuntu itself, if LINUXKPI_KO names it (docs/nucleo.md, N16: it is not in the
/// repository): 8139cp.ko asks for 96 functions, 8139too.ko for 93; every relocation either has is
/// one of the five.
#[test]
fn the_real_8139too() {
    let Some(path) = std::env::var_os("LINUXKPI_KO") else { return };
    let f = std::fs::read(path).unwrap();
    let o = Object::read(&f).unwrap();
    let wants = o.wants().len();
    assert!(wants == 96 || wants == 93, "{:?}", o.wants());
    let l = o.layout(BASE);
    assert!(o.address(&l, "init_module").is_some());
    // Each name its own address, the same each time it is asked.
    let image = o.load(&l, |n| {
        Some(0x4800_0000 + n.bytes().fold(0u64, |h, b| h.wrapping_mul(31).wrapping_add(b as u64)) % 0x10_0000 * 16)
    });
    assert!(image.is_ok(), "{:?}", image.err());
    println!("{wants} asked for; {} pages, {} of code", l.pages, l.code_pages);
}
