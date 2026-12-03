//! Generates Swift bindings from the compiled `tether-ffi` library. `Scripts/build-core.sh` runs it.

fn main() {
    uniffi::uniffi_bindgen_swift();
}
