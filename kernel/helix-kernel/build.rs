// The kernel is linked at fixed addresses in the top 2 GiB (linker.ld).
fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    println!("cargo:rustc-link-arg=-T{dir}/linker.ld");
    println!("cargo:rerun-if-changed=linker.ld");
    // The user programs it carries (programs.rs).
    println!("cargo:rerun-if-env-changed=HELIX_USER_DIR");
    if let Ok(user) = std::env::var("HELIX_USER_DIR") {
        for program in ["worker", "owner", "kread", "otherwrite", "privileged", "badsys", "bench", "quick", "overflow"]
        {
            println!("cargo:rerun-if-changed={user}/{program}");
        }
    }
}
