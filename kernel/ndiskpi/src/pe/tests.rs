use super::*;
use alloc::string::ToString;

#[test]
fn not_a_driver() {
    assert!(matches!(Image::read(b"hola"), Err(Error::Bad(_))));
    let mut f = vec![0u8; 512];
    f[..2].copy_from_slice(b"MZ");
    f[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    assert!(matches!(Image::read(&f), Err(Error::Bad("no PE signature"))));
    f[0x80..0x84].copy_from_slice(b"PE\0\0");
    f[0x84..0x86].copy_from_slice(&0x14cu16.to_le_bytes()); // i386
    assert!(matches!(Image::read(&f), Err(Error::Bad("not for x86-64"))));
}

/// virtio-win's netkvm.sys itself, if NDISKPI_SYS names it (docs/nucleo.md, N17: it is not in the
/// repository): 100 imports from three DLLs, two runs of code, its 216 relocations, its cookie.
#[test]
fn the_real_netkvm() {
    let Some(path) = std::env::var_os("NDISKPI_SYS") else { return };
    let f = std::fs::read(path).unwrap();
    let img = Image::read(&f).unwrap();
    let wants = img.wants().unwrap();
    assert_eq!(wants.len(), 100, "{wants:?}");
    let mut dlls: Vec<String> = wants.iter().map(|(d, _)| d.to_ascii_lowercase()).collect();
    dlls.sort();
    dlls.dedup();
    assert_eq!(dlls, ["hal.dll", "ndis.sys", "ntoskrnl.exe"].map(|s| s.to_string()));
    assert_eq!(img.code_ranges(), vec![(0x1000, 0x27000), (0x2e000, 0x30000)]);
    let cookie = img.security_cookie().unwrap().expect("built with /GS");
    // Every import given an address of its own; at its own base and at another.
    let give =
        |d: &str, n: &str| Some(0x7000_0000 + (d.len() as u64 * 4096 + n.bytes().map(|b| b as u64).sum::<u64>()) * 16);
    let at_home = img.load(img.image_base, 0x1234_5678_9abc, give).unwrap();
    let moved = img.load(0x2_0000_0000, 0x1234_5678_9abc, give).unwrap();
    assert_eq!(u64::from_le_bytes(at_home[cookie as usize..cookie as usize + 8].try_into().unwrap()), 0x1234_5678_9abc);
    // Where they differ, by the bases' difference: the relocated 64-bit addresses.
    let delta = 0x2_0000_0000u64.wrapping_sub(img.image_base);
    let mut moved_words = 0;
    for at in (0..at_home.len() - 8).step_by(8) {
        let (a, b) = (
            u64::from_le_bytes(at_home[at..at + 8].try_into().unwrap()),
            u64::from_le_bytes(moved[at..at + 8].try_into().unwrap()),
        );
        if a != b {
            assert_eq!(b.wrapping_sub(a), delta, "at {at:#x}");
            moved_words += 1;
        }
    }
    assert!(moved_words > 100, "{moved_words} words relocated");
    // And one import not given: said as dll!name, and nothing loads.
    let r = img.load(img.image_base, 1, |d, n| (n != "NdisMSleep").then(|| give(d, n)).flatten());
    assert_eq!(r, Err(Error::Missing(vec!["NDIS.SYS!NdisMSleep".to_string()])));
}
