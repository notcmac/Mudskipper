fn main() {
    println!("cargo:rustc-link-arg-cdylib=/DELAYLOAD:mudskipper-probe-delayed.dll");
    println!("cargo:rustc-link-lib=delayimp");
}
