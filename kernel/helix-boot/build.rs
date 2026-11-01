// helix-boot carries the kernel inside (include_bytes!): rebuild when the kernel changes.
fn main() {
    println!("cargo:rerun-if-env-changed=HELIX_KERNEL_ELF");
    if let Ok(path) = std::env::var("HELIX_KERNEL_ELF") {
        println!("cargo:rerun-if-changed={path}");
    }
}
