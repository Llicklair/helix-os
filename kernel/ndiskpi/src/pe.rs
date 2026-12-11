//! Windows's drivers as its loader reads them (the PE/COFF specification): a PE32+ image for
//! x86-64, its sections at their relative addresses from a base, its base relocations (DIR64, the
//! only kind NetKVM has: 216 of them), its imports by name from each DLL (ndis.sys, ntoskrnl.exe,
//! hal.dll), and the security cookie of its load configuration, which the code built with /GS
//! checks and the loader is the one to set.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

const PAGE: u64 = 4096;
const MACHINE_AMD64: u16 = 0x8664;
const PE32_PLUS: u16 = 0x20b;
const EXECUTE: u32 = 0x2000_0000;
const DIR_IMPORT: usize = 1;
const DIR_RELOC: usize = 5;
const DIR_LOAD_CONFIG: usize = 10;
const REL_ABSOLUTE: u16 = 0;
const REL_DIR64: u16 = 10;
/// IMAGE_LOAD_CONFIG_DIRECTORY64's SecurityCookie, a virtual address.
const SECURITY_COOKIE: usize = 0x58;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// Not a PE32+ image for x86-64, or one that does not hold together.
    Bad(&'static str),
    /// A base relocation of a type this loader does not do.
    Relocation(u16),
    /// What the driver imports and is not given: "dll!name", each once.
    Missing(Vec<String>),
}

#[derive(Clone, Debug)]
pub struct Section {
    pub name: String,
    pub rva: u32,
    pub size: u32,
    pub raw: u32,
    pub raw_size: u32,
    pub characteristics: u32,
}

/// A driver, read.
pub struct Image<'a> {
    pub file: &'a [u8],
    pub image_base: u64,
    pub size_of_image: u32,
    pub size_of_headers: u32,
    pub entry: u32,
    pub sections: Vec<Section>,
    directories: Vec<(u32, u32)>,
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
/// A NUL-ended ASCII name at `at` of `b`.
fn name_at(b: &[u8], at: usize) -> Result<String, Error> {
    let rest = b.get(at..).ok_or(Error::Bad("a name out of the image"))?;
    let len = rest.iter().take(512).position(|&c| c == 0).ok_or(Error::Bad("a name with no end"))?;
    core::str::from_utf8(&rest[..len]).map(String::from).map_err(|_| Error::Bad("a name that is not ASCII"))
}

impl<'a> Image<'a> {
    pub fn read(file: &'a [u8]) -> Result<Self, Error> {
        if file.get(..2) != Some(b"MZ") {
            return Err(Error::Bad("no MZ"));
        }
        let pe = u32_at(file, 0x3c)? as usize;
        if file.get(pe..pe + 4) != Some(b"PE\0\0") {
            return Err(Error::Bad("no PE signature"));
        }
        let coff = pe + 4;
        if u16_at(file, coff)? != MACHINE_AMD64 {
            return Err(Error::Bad("not for x86-64"));
        }
        let sections_count = u16_at(file, coff + 2)? as usize;
        let optional_size = u16_at(file, coff + 16)? as usize;
        let opt = coff + 20;
        if u16_at(file, opt)? != PE32_PLUS {
            return Err(Error::Bad("not PE32+"));
        }
        let entry = u32_at(file, opt + 16)?;
        let image_base = u64_at(file, opt + 24)?;
        if u32_at(file, opt + 32)? as u64 != PAGE {
            return Err(Error::Bad("its sections are not page-aligned"));
        }
        let size_of_image = u32_at(file, opt + 56)?;
        let size_of_headers = u32_at(file, opt + 60)?;
        let count = (u32_at(file, opt + 108)? as usize).min(16);
        let mut directories = Vec::with_capacity(count);
        for i in 0..count {
            directories.push((u32_at(file, opt + 112 + i * 8)?, u32_at(file, opt + 116 + i * 8)?));
        }
        let mut sections = Vec::with_capacity(sections_count);
        for i in 0..sections_count {
            let h = opt + optional_size + i * 40;
            let raw_name = file.get(h..h + 8).ok_or(Error::Bad("cut short"))?;
            let end = raw_name.iter().position(|&c| c == 0).unwrap_or(8);
            let s = Section {
                name: String::from_utf8_lossy(&raw_name[..end]).into_owned(),
                size: u32_at(file, h + 8)?,
                rva: u32_at(file, h + 12)?,
                raw_size: u32_at(file, h + 16)?,
                raw: u32_at(file, h + 20)?,
                characteristics: u32_at(file, h + 36)?,
            };
            if s.raw as u64 + s.raw_size as u64 > file.len() as u64 {
                return Err(Error::Bad("a section out of the file"));
            }
            if s.rva as u64 + s.size.max(s.raw_size) as u64 > size_of_image as u64
                || !(s.rva as u64).is_multiple_of(PAGE)
            {
                return Err(Error::Bad("a section out of the image"));
            }
            sections.push(s);
        }
        if size_of_headers > size_of_image || size_of_headers as usize > file.len() {
            return Err(Error::Bad("its headers"));
        }
        Ok(Self { file, image_base, size_of_image, size_of_headers, entry, sections, directories })
    }

    fn directory(&self, i: usize) -> Option<(u32, u32)> {
        self.directories.get(i).copied().filter(|&(rva, size)| rva != 0 && size != 0)
    }

    /// The image as it is in memory, before anything is done to it: its headers and each
    /// section's bytes at its place (zeros after them).
    fn mapped(&self) -> Vec<u8> {
        let mut image = vec![0u8; self.size_of_image as usize];
        image[..self.size_of_headers as usize].copy_from_slice(&self.file[..self.size_of_headers as usize]);
        for s in &self.sections {
            let n = s.raw_size.min(s.size.max(s.raw_size)) as usize;
            let n = n.min(self.size_of_image as usize - s.rva as usize);
            image[s.rva as usize..s.rva as usize + n].copy_from_slice(&self.file[s.raw as usize..s.raw as usize + n]);
        }
        image
    }

    /// Each import, "dll" and name, in the order of the import table.
    pub fn wants(&self) -> Result<Vec<(String, String)>, Error> {
        Ok(self.imports(&self.mapped())?.into_iter().map(|(dll, name, _)| (dll, name)).collect())
    }

    /// Each import of `image` (this image, mapped): its DLL, its name (`#n` if by ordinal) and
    /// where in the import address table its address goes.
    fn imports(&self, image: &[u8]) -> Result<Vec<(String, String, usize)>, Error> {
        let mut out = Vec::new();
        let Some((table, _)) = self.directory(DIR_IMPORT) else { return Ok(out) };
        for d in 0.. {
            let at = table as usize + d * 20;
            let (names, dll, iat) = (u32_at(image, at)?, u32_at(image, at + 12)?, u32_at(image, at + 16)?);
            if names == 0 && dll == 0 && iat == 0 {
                break;
            }
            let dll = name_at(image, dll as usize)?;
            // The names, from the lookup table if there is one (the address table is the same
            // before the load).
            let thunks = if names != 0 { names } else { iat } as usize;
            for i in 0.. {
                let entry = u64_at(image, thunks + i * 8)?;
                if entry == 0 {
                    break;
                }
                let name = if entry >> 63 != 0 {
                    alloc::format!("#{}", entry & 0xffff)
                } else {
                    name_at(image, (entry & 0x7fff_ffff) as usize + 2)?
                };
                out.push((dll.clone(), name, iat as usize + i * 8));
            }
        }
        Ok(out)
    }

    /// The runs of pages, relative to the base, of the sections that run (`[start, end)`): they
    /// become code once the image is loaded; the rest stays data.
    pub fn code_ranges(&self) -> Vec<(u64, u64)> {
        let mut runs: Vec<(u64, u64)> = Vec::new();
        for s in self.sections.iter().filter(|s| s.characteristics & EXECUTE != 0) {
            let (start, end) = (s.rva as u64, (s.rva as u64 + s.size.max(s.raw_size) as u64).next_multiple_of(PAGE));
            match runs.last_mut() {
                Some(last) if last.1 >= start => last.1 = last.1.max(end),
                _ => runs.push((start, end)),
            }
        }
        runs
    }

    /// Where the security cookie is, relative to the base, if the driver has one.
    pub fn security_cookie(&self) -> Result<Option<u64>, Error> {
        let Some((at, size)) = self.directory(DIR_LOAD_CONFIG) else { return Ok(None) };
        if (size as usize) < SECURITY_COOKIE + 8 {
            return Ok(None);
        }
        let image = self.mapped();
        let va = u64_at(&image, at as usize + SECURITY_COOKIE)?;
        Ok((va != 0).then(|| va - self.image_base))
    }

    /// The image as it is to be at `base`: relocated, each import given by `give(dll, name)` (its
    /// address, written in the import address table) or the load refused with every one that was
    /// not, and the security cookie, if it has one, set to `cookie`.
    pub fn load(&self, base: u64, cookie: u64, give: impl Fn(&str, &str) -> Option<u64>) -> Result<Vec<u8>, Error> {
        let mut image = self.mapped();
        // Base relocations: blocks of a page's RVA, the block's size, and 16-bit entries.
        let delta = base.wrapping_sub(self.image_base);
        if let Some((table, size)) = self.directory(DIR_RELOC) {
            let mut at = table as usize;
            let end = table as usize + size as usize;
            while at + 8 <= end {
                let (page, block) = (u32_at(&image, at)? as usize, u32_at(&image, at + 4)? as usize);
                if block < 8 || at + block > end {
                    return Err(Error::Bad("a relocation block"));
                }
                for e in (at + 8..at + block).step_by(2) {
                    let entry = u16_at(&image, e)?;
                    match entry >> 12 {
                        REL_ABSOLUTE => {}
                        REL_DIR64 => {
                            let place = page + (entry & 0xfff) as usize;
                            let v = u64_at(&image, place)?.wrapping_add(delta);
                            image[place..place + 8].copy_from_slice(&v.to_le_bytes());
                        }
                        other => return Err(Error::Relocation(other)),
                    }
                }
                at += block;
            }
        }
        // Imports, into the import address table.
        let mut missing = Vec::new();
        for (dll, name, slot) in self.imports(&image)? {
            match give(&dll, &name) {
                Some(address) => image[slot..slot + 8].copy_from_slice(&address.to_le_bytes()),
                None => missing.push(alloc::format!("{dll}!{name}")),
            }
        }
        if !missing.is_empty() {
            return Err(Error::Missing(missing));
        }
        if let Some(at) = self.security_cookie()? {
            let at = at as usize;
            image
                .get_mut(at..at + 8)
                .ok_or(Error::Bad("the security cookie out of the image"))?
                .copy_from_slice(&cookie.to_le_bytes());
        }
        Ok(image)
    }
}

#[cfg(test)]
mod tests;
