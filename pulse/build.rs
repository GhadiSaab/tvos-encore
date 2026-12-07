fn main() {
    // Soloist dlopens "libpulse.so.0": the library says that's its name.
    println!("cargo:rustc-cdylib-link-arg=-Wl,-soname,libpulse.so.0");
}
