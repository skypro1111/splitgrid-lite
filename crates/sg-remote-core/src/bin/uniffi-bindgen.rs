#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn main() {
    uniffi::uniffi_bindgen_main();
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn main() {}
