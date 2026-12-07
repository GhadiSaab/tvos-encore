fn main() {
    // Soloist dlopens "libpulse.so.0".
    println!("cargo:rustc-cdylib-link-arg=-Wl,-soname,libpulse.so.0");
}
