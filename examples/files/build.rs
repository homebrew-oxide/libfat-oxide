// SPDX-License-Identifier: BSD-3-Clause

fn main() {
    let script =
        if std::env::var_os("CARGO_FEATURE_WII").is_some() { "wii.ld" } else { "gamecube.ld" };
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("powerpc") {
        println!("cargo::rustc-link-arg=-T{script}");
    }
}
