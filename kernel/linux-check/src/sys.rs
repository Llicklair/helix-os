//! For the pieces of docs/ampliacion.md: services and clients the system boot test uses.
//! - `saludo`: a service of /etc/helix/services.d/pruebas (S1): says one line, which goes to
//!   its log, and stays 30 s.

pub fn saludo() {
    println!("saludo: hola (process {})", std::process::id());
    std::thread::sleep(std::time::Duration::from_secs(30));
}
