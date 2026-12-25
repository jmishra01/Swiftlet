fn main() {
    // On macOS, the linker only accepts the symbols that Python provides later with extra
    // arguments. Maturin passes them, but plain `cargo build` does not.
    pyo3_build_config::add_extension_module_link_args();
}
