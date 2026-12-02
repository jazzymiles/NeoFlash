use std::path::{Path, PathBuf};
use std::process::Command;

fn run_git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn watch_git_path(rel: &str) {
    if let Some(path_str) = run_git(&["rev-parse", "--path-format=absolute", "--git-path", rel])
        .or_else(|| run_git(&["rev-parse", "--git-path", rel]))
    {
        let path = Path::new(&path_str);
        if path.exists() {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
}

fn push_u16_le(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_u32_le(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn pad4(buf: &mut Vec<u8>) {
    let pad = (4 - (buf.len() % 4)) % 4;
    buf.resize(buf.len() + pad, 0);
}

fn push_res_entry(buf: &mut Vec<u8>, type_id: u16, name_id: u16, payload: &[u8], lang_id: u16) {
    push_u32_le(buf, payload.len() as u32);
    push_u32_le(buf, 32);
    push_u16_le(buf, 0xFFFF);
    push_u16_le(buf, type_id);
    push_u16_le(buf, 0xFFFF);
    push_u16_le(buf, name_id);
    push_u32_le(buf, 0);
    push_u16_le(buf, 0x1030);
    push_u16_le(buf, lang_id);
    push_u32_le(buf, 0);
    push_u32_le(buf, 0);
    buf.extend_from_slice(payload);
    pad4(buf);
}

fn encode_utf16z(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity((text.len() + 1) * 2);
    for unit in text.encode_utf16().chain(std::iter::once(0)) {
        push_u16_le(&mut out, unit);
    }
    out
}

fn build_version_node(key: &str, value: &[u8], children: &[Vec<u8>], is_text: bool) -> Vec<u8> {
    let mut node = Vec::new();
    push_u16_le(&mut node, 0); // wLength placeholder
    let w_val_len = if is_text {
        (value.len() / 2) as u16
    } else {
        value.len() as u16
    };
    push_u16_le(&mut node, w_val_len);
    push_u16_le(&mut node, u16::from(is_text));
    node.extend_from_slice(&encode_utf16z(key));
    pad4(&mut node);
    node.extend_from_slice(value);
    if !children.is_empty() {
        pad4(&mut node);
        for (idx, child) in children.iter().enumerate() {
            node.extend_from_slice(child);
            if idx + 1 < children.len() {
                pad4(&mut node);
            }
        }
    }
    let total_len = node.len() as u16;
    node[0..2].copy_from_slice(&total_len.to_le_bytes());
    node
}

fn build_vs_version_info(version_quad: (u16, u16, u16, u16), strings: &[(&str, &str)]) -> Vec<u8> {
    let (v1, v2, v3, v4) = version_quad;
    let ms = (u32::from(v1) << 16) | u32::from(v2);
    let ls = (u32::from(v3) << 16) | u32::from(v4);
    let mut fixed = Vec::with_capacity(52);
    for word in [
        0xFEEF_04BD, // dwSignature
        0x0001_0000, // dwStrucVersion
        ms,          // dwFileVersionMS
        ls,          // dwFileVersionLS
        ms,          // dwProductVersionMS
        ls,          // dwProductVersionLS
        0x0000_003F, // dwFileFlagsMask
        0x0000_0000, // dwFileFlags
        0x0004_0004, // dwFileOS = VOS_NT_WINDOWS32
        0x0000_0001, // dwFileType = VFT_APP
        0x0000_0000, // dwFileSubtype
        0x0000_0000, // dwFileDateMS
        0x0000_0000, // dwFileDateLS
    ] {
        push_u32_le(&mut fixed, word);
    }

    let str_nodes: Vec<Vec<u8>> = strings
        .iter()
        .map(|(k, v)| build_version_node(k, &encode_utf16z(v), &[], true))
        .collect();
    let string_table = build_version_node("040904B0", &[], &str_nodes, true);
    let string_file_info = build_version_node("StringFileInfo", &[], &[string_table], true);

    let mut translation = Vec::with_capacity(4);
    push_u16_le(&mut translation, 0x0409);
    push_u16_le(&mut translation, 0x04B0);
    let var_node = build_version_node("Translation", &translation, &[], false);
    let var_file_info = build_version_node("VarFileInfo", &[], &[var_node], true);

    build_version_node(
        "VS_VERSION_INFO",
        &fixed,
        &[string_file_info, var_file_info],
        false,
    )
}

fn append_ico_resources(res_buf: &mut Vec<u8>, ico_path: &Path) {
    let ico = std::fs::read(ico_path)
        .unwrap_or_else(|e| panic!("failed to read Windows icon {}: {e}", ico_path.display()));
    assert!(
        ico.len() >= 6,
        "invalid .ico header in {}",
        ico_path.display()
    );
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    assert!(
        reserved == 0 && ico_type == 1 && count > 0,
        "unexpected .ico header in {}",
        ico_path.display()
    );

    let mut grp_dir = Vec::with_capacity(6 + usize::from(count) * 14);
    push_u16_le(&mut grp_dir, 0);
    push_u16_le(&mut grp_dir, 1);
    push_u16_le(&mut grp_dir, count);

    for idx in 0..usize::from(count) {
        let off = 6 + idx * 16;
        assert!(
            off + 16 <= ico.len(),
            "truncated .ico directory in {}",
            ico_path.display()
        );
        let width = ico[off];
        let height = ico[off + 1];
        let color_count = ico[off + 2];
        let entry_res = ico[off + 3];
        let planes = u16::from_le_bytes([ico[off + 4], ico[off + 5]]);
        let bit_count = u16::from_le_bytes([ico[off + 6], ico[off + 7]]);
        let bytes_in_res =
            u32::from_le_bytes([ico[off + 8], ico[off + 9], ico[off + 10], ico[off + 11]]);
        let img_off =
            u32::from_le_bytes([ico[off + 12], ico[off + 13], ico[off + 14], ico[off + 15]])
                as usize;
        let end = img_off + bytes_in_res as usize;
        assert!(
            end <= ico.len(),
            "truncated .ico frame {idx} in {}",
            ico_path.display()
        );
        let icon_id = (idx + 1) as u16;
        // RT_ICON = 3
        push_res_entry(res_buf, 3, icon_id, &ico[img_off..end], 0x0409);

        grp_dir.extend_from_slice(&[width, height, color_count, entry_res]);
        push_u16_le(&mut grp_dir, if planes == 0 { 1 } else { planes });
        push_u16_le(&mut grp_dir, if bit_count == 0 { 32 } else { bit_count });
        push_u32_le(&mut grp_dir, bytes_in_res);
        push_u16_le(&mut grp_dir, icon_id);
    }

    // RT_GROUP_ICON = 14, ID = 1
    push_res_entry(res_buf, 14, 1, &grp_dir, 0x0409);
}

fn emit_windows_pe_resources(commit: &str, build_number_str: &str) {
    let manifest_dir =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR must be set"));
    let ico_path = manifest_dir.join("assets/app-icon/windows/NeoFlash.ico");
    println!("cargo:rerun-if-changed={}", ico_path.display());

    let major: u16 = std::env::var("CARGO_PKG_VERSION_MAJOR")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let minor: u16 = std::env::var("CARGO_PKG_VERSION_MINOR")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let patch: u16 = std::env::var("CARGO_PKG_VERSION_PATCH")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let build_u64: u64 = build_number_str.trim().parse().unwrap_or(0);
    let build_u16 = build_u64.min(u64::from(u16::MAX)) as u16;
    let pkg_version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".to_owned());
    let commit_trimmed = commit.trim();
    let short_commit: String = commit_trimmed.chars().take(7).collect();
    let file_ver_str = format!("{major}.{minor}.{patch}.{build_u64}");
    let manifest_ver_str = format!("{major}.{minor}.{patch}.{build_u16}");
    let product_ver_str = format!("{pkg_version} (build {build_u64}, commit {short_commit})");
    let identity_marker = format!(
        "__NEOFLASH_BUILD_IDENTITY__:v1:version={pkg_version}:commit={commit_trimmed}:build={build_u64}"
    );

    let mut res = Vec::with_capacity(24 * 1024);
    // 32-byte empty 32-bit .res file marker header
    push_res_entry(&mut res, 0, 0, &[], 0);
    append_ico_resources(&mut res, &ico_path);

    let version_info = build_vs_version_info(
        (major, minor, patch, build_u16),
        &[
            ("CompanyName", "NeoFlash Contributors"),
            (
                "FileDescription",
                "NeoFlash Vector Animation and HTML5 Authoring Environment",
            ),
            ("FileVersion", &file_ver_str),
            ("GitCommit", commit_trimmed),
            ("InternalName", "neoflash-editor"),
            (
                "LegalCopyright",
                "Copyright (c) NeoFlash Contributors. Licensed under MIT OR Apache-2.0.",
            ),
            ("OriginalFilename", "neoflash-editor.exe"),
            ("ProductName", "NeoFlash"),
            ("ProductVersion", &product_ver_str),
        ],
    );
    // RT_VERSION = 16, ID = 1
    push_res_entry(&mut res, 16, 1, &version_info, 0x0409);

    let manifest_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<!-- {identity_marker} -->\n<assembly xmlns=\"urn:schemas-microsoft-com:asm.v1\" manifestVersion=\"1.0\" xmlns:asmv3=\"urn:schemas-microsoft-com:asm.v3\">\n  <assemblyIdentity type=\"win32\" name=\"NeoFlash.Editor\" version=\"{manifest_ver_str}\" processorArchitecture=\"*\"/>\n  <description>NeoFlash Vector Animation and Interactive HTML5 Authoring Environment</description>\n  <trustInfo xmlns=\"urn:schemas-microsoft-com:asm.v3\">\n    <security>\n      <requestedPrivileges>\n        <requestedExecutionLevel level=\"asInvoker\" uiAccess=\"false\"/>\n      </requestedPrivileges>\n    </security>\n  </trustInfo>\n  <compatibility xmlns=\"urn:schemas-microsoft-com:compatibility.v1\">\n    <application>\n      <supportedOS Id=\"{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}\"/>\n    </application>\n  </compatibility>\n  <asmv3:application>\n    <asmv3:windowsSettings>\n      <dpiAware xmlns=\"http://schemas.microsoft.com/SMI/2005/WindowsSettings\">true/pm</dpiAware>\n      <dpiAwareness xmlns=\"http://schemas.microsoft.com/SMI/2016/WindowsSettings\">PerMonitorV2, PerMonitor</dpiAwareness>\n      <longPathAware xmlns=\"http://schemas.microsoft.com/SMI/2016/WindowsSettings\">true</longPathAware>\n    </asmv3:windowsSettings>\n  </asmv3:application>\n</assembly>\n"
    );
    // RT_MANIFEST = 24, ID = 1 (CREATEPROCESS_MANIFEST_RESOURCE_ID)
    push_res_entry(&mut res, 24, 1, manifest_xml.as_bytes(), 0x0409);

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR must be set"));
    let res_path = out_dir.join("neoflash-editor.res");
    std::fs::write(&res_path, res).expect("failed to write neoflash-editor.res");
    println!(
        "cargo:rustc-link-arg-bin=neoflash-editor={}",
        res_path.display()
    );
}

fn main() {
    println!("cargo:rerun-if-env-changed=NEOFLASH_BUILD_NUMBER");
    println!("cargo:rerun-if-env-changed=NEOFLASH_GIT_COMMIT");

    watch_git_path("HEAD");
    watch_git_path("logs/HEAD");
    if let Some(symref) = run_git(&["symbolic-ref", "-q", "HEAD"]) {
        watch_git_path(&symref);
    }
    watch_git_path("packed-refs");

    let commit = std::env::var("NEOFLASH_GIT_COMMIT")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && s != "unknown")
        .or_else(|| run_git(&["rev-parse", "--verify", "HEAD"]))
        .unwrap_or_else(|| "dev".to_owned());

    let build_number = std::env::var("NEOFLASH_BUILD_NUMBER")
        .ok()
        .filter(|s| s.trim().parse::<u64>().is_ok_and(|n| n > 0))
        .or_else(|| {
            run_git(&["rev-list", "--count", "HEAD"])
                .filter(|s| s.trim().parse::<u64>().is_ok_and(|n| n > 0))
        })
        .unwrap_or_else(|| "0".to_owned());

    let commit_trimmed = commit.trim();
    let build_trimmed = build_number.trim();
    println!("cargo:rustc-env=NEOFLASH_GIT_COMMIT={commit_trimmed}");
    println!("cargo:rustc-env=NEOFLASH_BUILD_NUMBER={build_trimmed}");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "windows" {
        emit_windows_pe_resources(commit_trimmed, build_trimmed);
    } else if target_os == "macos" {
        let pkg_version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".to_owned());
        let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR must be set"));
        let id_path = out_dir.join("neoflash-build-identity.txt");
        let marker = format!(
            "__NEOFLASH_BUILD_IDENTITY__:v1:version={pkg_version}:commit={commit_trimmed}:build={build_trimmed}\n"
        );
        std::fs::write(&id_path, marker).expect("failed to write neoflash-build-identity.txt");
        println!(
            "cargo:rustc-link-arg-bin=neoflash-editor=-Wl,-sectcreate,__TEXT,__nf_build_id,{}",
            id_path.display()
        );
    }
}
