use std::{env, fs, path::PathBuf, process::Command};

// Cargo can find MSVC without a Developer Command Prompt, where rc.exe is off PATH.
fn sdk_rc() -> Option<PathBuf> {
    let bin = PathBuf::from(env::var_os("ProgramFiles(x86)")?).join("Windows Kits/10/bin");
    let host = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    fs::read_dir(bin)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let version = entry
                .file_name()
                .to_str()?
                .split('.')
                .map(str::parse::<u32>)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            let rc = entry.path().join(host).join("rc.exe");
            rc.is_file().then_some((version, rc))
        })
        .max()
        .map(|(_, rc)| rc)
}

fn main() {
    println!("cargo:rerun-if-changed=assets/ytune.rc");
    println!("cargo:rerun-if-changed=assets/ytune.ico");
    println!("cargo:rerun-if-env-changed=YTUNE_BUILD");
    if env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }

    // Windows stores each version component in a 16-bit word.
    let build = env::var("YTUNE_BUILD").unwrap_or_else(|_| "0".into());
    let version = [
        "CARGO_PKG_VERSION_MAJOR",
        "CARGO_PKG_VERSION_MINOR",
        "CARGO_PKG_VERSION_PATCH",
    ]
    .map(|key| env::var(key).unwrap())
    .into_iter()
    .chain([build])
    .map(|part| {
        part.parse::<u16>()
            .expect("Invalid Windows version component")
            .to_string()
    })
    .collect::<Vec<_>>();
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let rc = out.join("ytune.rc");
    fs::write(
        &rc,
        include_str!("assets/ytune.rc")
            .replace("@NUMERIC@", &version.join(","))
            .replace("@VERSION@", &version.join(".")),
    )
    .unwrap();

    let msvc = env::var("CARGO_CFG_TARGET_ENV").unwrap() == "msvc";
    let obj = out.join(if msvc { "ytune.res" } else { "ytune.o" });
    let status = if msvc {
        Command::new(sdk_rc().unwrap_or_else(|| "rc.exe".into()))
            .args(["/nologo", "/fo"])
            .arg(&obj)
            .arg(&rc)
            .status()
    } else {
        let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap();
        Command::new(format!("{arch}-w64-mingw32-windres"))
            .arg("-i")
            .arg(&rc)
            .args(["-O", "coff", "-o"])
            .arg(&obj)
            .status()
    }
    .expect("Install the Windows SDK or matching MinGW windres resource compiler");
    assert!(
        status.success(),
        "Windows resource compilation failed: {status}"
    );
    println!("cargo:rustc-link-arg-bin=ytune={}", obj.display());
}
