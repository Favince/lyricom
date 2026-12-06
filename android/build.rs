//! The song preview plays through rodio -> cpal -> oboe (C++). oboe links libc++_static, but since
//! NDK r23 the C++ ABI runtime (__cxa_pure_virtual and friends) is a separate library.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        println!("cargo:rustc-link-lib=c++abi");
    }
}
