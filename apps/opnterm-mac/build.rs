// SPDX-License-Identifier: GPL-3.0-or-later
//! Windows: embeds the app icon in the executable. Nothing elsewhere.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=assets/opnterm.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    embed_resource::compile(
        "assets/opnterm.rc",
        embed_resource::ParamsIncludeDirs(["assets"]),
    )
    .manifest_optional()
    .expect("could not embed the Windows icon");
}
