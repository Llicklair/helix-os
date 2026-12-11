//! Linux's modules as its own loader reads them (kernel/module/main.c): an ELF64 relocatable
//! object for x86-64, its sections that take memory laid out at a base, its symbols, and the five
//! relocations that the modules of Ubuntu's kernel 6.8 use (R_X86_64_64, PC32, PLT32, 32S and
//! PC64; 8139too.ko has 1 748 of them).
//!
//! The layout has two parts, a page apart: first the sections that run (`SHF_EXECINSTR`), which
//! become code once relocated (the kernel's CODE call: never writable and runnable at once),
//! then every other section that takes memory (data, read-only data, and the zeroed ones).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

const PAGE: u64 = 4096;
const ET_REL: u16 = 1;
const EM_X86_64: u16 = 62;
const SHT_SYMTAB: u32 = 2;
const SHT_RELA: u32 = 4;
const SHT_NOBITS: u32 = 8;
const SHF_ALLOC: u64 = 2;
const SHF_EXECINSTR: u64 = 4;
const SHN_UNDEF: u16 = 0;
const SHN_ABS: u16 = 0xfff1;
const SHN_COMMON: u16 = 0xfff2;
const STB_LOCAL: u8 = 0;

pub const R_X86_64_64: u32 = 1;
pub const R_X86_64_PC32: u32 = 2;
pub const R_X86_64_PLT32: u32 = 4;
pub const R_X86_64_32: u32 = 10;
pub const R_X86_64_32S: u32 = 11;
pub const R_X86_64_PC64: u32 = 24;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// Not an ELF64 relocatable object for x86-64, or one that does not hold together.
    Bad(&'static str),
    /// A relocation of a type this loader does not do: its number.
    Relocation(u32),
    /// A relocated value that does not fit where it goes: the relocation's type and its offset
    /// in its section.
    Overflow(u32, u64),
    /// Symbols the module asks for and is not given, by name (D2).
    Missing(Vec<String>),
}

#[derive(Clone, Debug)]
pub struct Section {
    pub name: String,
    pub kind: u32,
    pub flags: u64,
    pub offset: u64,
    pub size: u64,
    pub link: u32,
    pub info: u32,
    pub align: u64,
}

#[derive(Clone, Debug)]
pub struct Symbol {
    pub name: String,
    pub value: u64,
    pub section: u16,
    pub binding: u8,
}

/// A module, read.
pub struct Object<'a> {
    pub file: &'a [u8],
    pub sections: Vec<Section>,
    pub symbols: Vec<Symbol>,
}

fn u16_at(b: &[u8], at: usize) -> Result<u16, Error> {
    b.get(at..at + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).ok_or(Error::Bad("cut short"))
}
fn u32_at(b: &[u8], at: usize) -> Result<u32, Error> {
    b.get(at..at + 4).map(|s| u32::from_le_bytes(s.try_into().unwrap())).ok_or(Error::Bad("cut short"))
}
fn u64_at(b: &[u8], at: usize) -> Result<u64, Error> {
    b.get(at..at + 8).map(|s| u64::from_le_bytes(s.try_into().unwrap())).ok_or(Error::Bad("cut short"))
}
fn name_at(b: &[u8], table: &Section, at: u32) -> Result<String, Error> {
    let start = table.offset as usize + at as usize;
    let end = (table.offset + table.size) as usize;
    let bytes = b.get(start..end).ok_or(Error::Bad("a name out of its table"))?;
    let len = bytes.iter().position(|&c| c == 0).ok_or(Error::Bad("a name with no end"))?;
    core::str::from_utf8(&bytes[..len]).map(String::from).map_err(|_| Error::Bad("a name that is not UTF-8"))
}

impl<'a> Object<'a> {
    pub fn read(file: &'a [u8]) -> Result<Self, Error> {
        if file.get(..4) != Some(b"\x7fELF") || file.get(4) != Some(&2) || file.get(5) != Some(&1) {
            return Err(Error::Bad("not a little-endian ELF64 file"));
        }
        if u16_at(file, 16)? != ET_REL || u16_at(file, 18)? != EM_X86_64 {
            return Err(Error::Bad("not a relocatable object for x86-64"));
        }
        let (shoff, shentsize, shnum, shstrndx) =
            (u64_at(file, 40)? as usize, u16_at(file, 58)? as usize, u16_at(file, 60)? as usize, u16_at(file, 62)?);
        if shentsize != 64 || shnum == 0 || shstrndx as usize >= shnum {
            return Err(Error::Bad("its section headers"));
        }
        let mut sections = Vec::with_capacity(shnum);
        for i in 0..shnum {
            let h = shoff + i * 64;
            let s = Section {
                name: String::new(),
                kind: u32_at(file, h + 4)?,
                flags: u64_at(file, h + 8)?,
                offset: u64_at(file, h + 24)?,
                size: u64_at(file, h + 32)?,
                link: u32_at(file, h + 40)?,
                info: u32_at(file, h + 44)?,
                align: u64_at(file, h + 48)?.max(1),
            };
            if s.kind != SHT_NOBITS && s.offset.checked_add(s.size).is_none_or(|e| e > file.len() as u64) {
                return Err(Error::Bad("a section out of the file"));
            }
            if !s.align.is_power_of_two() {
                return Err(Error::Bad("a section's alignment"));
            }
            sections.push(s);
        }
        let names = sections[shstrndx as usize].clone();
        for (i, section) in sections.iter_mut().enumerate() {
            section.name = name_at(file, &names, u32_at(file, shoff + i * 64)?)?;
        }
        let mut symbols = Vec::new();
        if let Some(table) = sections.iter().find(|s| s.kind == SHT_SYMTAB) {
            let strings = sections.get(table.link as usize).ok_or(Error::Bad("the symbols' names"))?.clone();
            for i in 0..(table.size / 24) as usize {
                let e = table.offset as usize + i * 24;
                let info = *file.get(e + 4).ok_or(Error::Bad("cut short"))?;
                symbols.push(Symbol {
                    name: name_at(file, &strings, u32_at(file, e)?)?,
                    value: u64_at(file, e + 8)?,
                    section: u16_at(file, e + 6)?,
                    binding: info >> 4,
                });
            }
        }
        Ok(Self { file, sections, symbols })
    }

    /// The names of the symbols the module asks for (undefined, and not local), each once, as
    /// they come.
    pub fn wants(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for s in &self.symbols {
            if s.section == SHN_UNDEF && s.binding != STB_LOCAL && !s.name.is_empty() && !out.contains(&s.name.as_str())
            {
                out.push(&s.name);
            }
        }
        out
    }

    /// Where each section that takes memory goes from `base` (`base` itself page-aligned): the
    /// code, then a page boundary, then the rest. None for the others.
    pub fn layout(&self, base: u64) -> Layout {
        let mut at = vec![None; self.sections.len()];
        let mut end = base;
        for pass_code in [true, false] {
            for (i, s) in self.sections.iter().enumerate() {
                if s.flags & SHF_ALLOC == 0 || (s.flags & SHF_EXECINSTR != 0) != pass_code {
                    continue;
                }
                end = end.next_multiple_of(s.align);
                at[i] = Some(end);
                end += s.size;
            }
            if pass_code {
                end = end.next_multiple_of(PAGE);
            }
        }
        let code_end = at
            .iter()
            .zip(&self.sections)
            .filter(|(_, s)| s.flags & SHF_EXECINSTR != 0)
            .filter_map(|(a, s)| a.map(|a| a + s.size))
            .max()
            .unwrap_or(base)
            .next_multiple_of(PAGE);
        Layout { base, at, code_pages: (code_end - base) / PAGE, pages: (end.next_multiple_of(PAGE) - base) / PAGE }
    }

    /// The address of a symbol the module defines, laid out as `layout` says.
    pub fn address(&self, layout: &Layout, name: &str) -> Option<u64> {
        let s = self.symbols.iter().find(|s| s.name == name && s.section != SHN_UNDEF)?;
        self.value(layout, s)
    }

    fn value(&self, layout: &Layout, s: &Symbol) -> Option<u64> {
        match s.section {
            SHN_UNDEF | SHN_COMMON => None,
            SHN_ABS => Some(s.value),
            i => layout.at.get(i as usize).copied().flatten().map(|a| a + s.value),
        }
    }

    /// The module's memory as it is to be at `layout.base`: each section's bytes in its place
    /// (zeros for those with none), its relocations done, every symbol it asks for given by
    /// `give` (its address) or the load refused with all those that were not.
    pub fn load(&self, layout: &Layout, give: impl Fn(&str) -> Option<u64>) -> Result<Vec<u8>, Error> {
        let mut image = vec![0u8; (layout.pages * PAGE) as usize];
        for (i, s) in self.sections.iter().enumerate() {
            if let (Some(a), true) = (layout.at[i], s.kind != SHT_NOBITS) {
                let at = (a - layout.base) as usize;
                image[at..at + s.size as usize]
                    .copy_from_slice(&self.file[s.offset as usize..(s.offset + s.size) as usize]);
            }
        }
        let missing: Vec<String> = self.wants().into_iter().filter(|n| give(n).is_none()).map(String::from).collect();
        if !missing.is_empty() {
            return Err(Error::Missing(missing));
        }
        for r in self.sections.iter().filter(|s| s.kind == SHT_RELA) {
            let Some(place) = layout.at.get(r.info as usize).copied().flatten() else {
                continue; // relocations of a section that takes no memory (debugging information)
            };
            for i in 0..(r.size / 24) as usize {
                let e = r.offset as usize + i * 24;
                let (offset, info, addend) =
                    (u64_at(self.file, e)?, u64_at(self.file, e + 8)?, u64_at(self.file, e + 16)? as i64);
                let (kind, index) = (info as u32, (info >> 32) as usize);
                let symbol = self.symbols.get(index).ok_or(Error::Bad("a relocation's symbol"))?;
                let s = match symbol.section {
                    SHN_UNDEF => give(&symbol.name).ok_or(Error::Bad("a symbol given before and not now"))?,
                    _ => {
                        self.value(layout, symbol).ok_or(Error::Bad("a relocation against a section with no place"))?
                    }
                };
                let p = place + offset;
                let at = (p - layout.base) as usize;
                let target = self.sections[r.info as usize].size;
                let wide = matches!(kind, R_X86_64_64 | R_X86_64_PC64);
                if offset + if wide { 8 } else { 4 } > target {
                    return Err(Error::Bad("a relocation out of its section"));
                }
                let sa = (s as i64).wrapping_add(addend);
                let put32 = |image: &mut [u8], v: i64, fits: bool| -> Result<(), Error> {
                    if !fits {
                        return Err(Error::Overflow(kind, offset));
                    }
                    image[at..at + 4].copy_from_slice(&(v as u32).to_le_bytes());
                    Ok(())
                };
                match kind {
                    R_X86_64_64 => image[at..at + 8].copy_from_slice(&(sa as u64).to_le_bytes()),
                    R_X86_64_PC64 => {
                        image[at..at + 8].copy_from_slice(&(sa.wrapping_sub(p as i64) as u64).to_le_bytes())
                    }
                    R_X86_64_PC32 | R_X86_64_PLT32 => {
                        let v = sa.wrapping_sub(p as i64);
                        put32(&mut image, v, i32::try_from(v).is_ok())?
                    }
                    R_X86_64_32S => put32(&mut image, sa, i32::try_from(sa).is_ok())?,
                    R_X86_64_32 => put32(&mut image, sa, u32::try_from(sa).is_ok())?,
                    other => return Err(Error::Relocation(other)),
                }
            }
        }
        Ok(image)
    }
}

/// Where a module's sections go.
#[derive(Debug)]
pub struct Layout {
    pub base: u64,
    /// Each section's address, if it takes memory.
    pub at: Vec<Option<u64>>,
    /// The first pages, from `base`, are the code.
    pub code_pages: u64,
    /// All the pages it takes.
    pub pages: u64,
}

#[cfg(test)]
mod tests;
