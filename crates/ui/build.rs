use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
const APP_ICON_GROUP_ID: u16 = 1;
const VERSION_INFO_ID: u16 = 1;
const MEM_FLAGS: u16 = 0x1030; // MOVEABLE | PURE | DISCARDABLE

fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let ico_path = manifest_dir.join("../../assets/icon.ico");
    let ico_bytes = fs::read(&ico_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", ico_path.display()));
    let mut res_bytes = build_res_from_ico(&ico_bytes).expect("valid assets/icon.ico");

    let pkg_ver = env!("CARGO_PKG_VERSION");
    let mut ver_parts = pkg_ver.split('.').map(|s| s.parse::<u16>().unwrap_or(0));
    let ver_tuple = (
        ver_parts.next().unwrap_or(0),
        ver_parts.next().unwrap_or(0),
        ver_parts.next().unwrap_or(0),
        0u16,
    );
    let file_ver = format!("{pkg_ver}.0");
    let ver_info = build_version_info(
        ver_tuple,
        &[
            ("ProductName", "DouNaiTypeless"),
            ("FileDescription", "豆奶语音输入 设置"),
            ("InternalName", "DouNaiTypeless-ui"),
            ("OriginalFilename", "DouNaiTypeless-ui.exe"),
            ("FileVersion", &file_ver),
            ("ProductVersion", pkg_ver),
        ],
    );
    write_res_entry(&mut res_bytes, RT_VERSION, VERSION_INFO_ID, &ver_info);

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let res_path = out_dir.join("app_icon.res");
    fs::write(&res_path, res_bytes)
        .unwrap_or_else(|e| panic!("failed to write {}: {e}", res_path.display()));

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "msvc" {
        println!("cargo:rustc-link-arg-bins={}", res_path.display());
    } else if target_env == "gnu" {
        let obj_path = out_dir.join("app_icon.o");
        match compile_res_with_windres(&res_path, &obj_path) {
            Ok(()) => println!("cargo:rustc-link-arg-bins={}", obj_path.display()),
            Err(msg) => println!("cargo:warning={msg}"),
        }
    }
}

fn compile_res_with_windres(res_path: &Path, obj_path: &Path) -> Result<(), String> {
    let status = Command::new("windres")
        .arg("-I")
        .arg("res")
        .arg("-O")
        .arg("coff")
        .arg("-i")
        .arg(res_path)
        .arg("-o")
        .arg(obj_path)
        .status()
        .map_err(|e| format!("windres unavailable, skipping PE resource embedding: {e}"))?;
    if !status.success() {
        return Err(format!("windres failed with status {status}"));
    }
    Ok(())
}

fn align4(buf: &mut Vec<u8>) {
    while buf.len() % 4 != 0 {
        buf.push(0);
    }
}

fn utf16_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn write_u16_slice(out: &mut Vec<u8>, units: &[u16]) {
    for &u in units {
        out.extend_from_slice(&u.to_le_bytes());
    }
}

fn build_ver_block(
    key: &str,
    w_type: u16,
    value_len_field: u16,
    value_bytes: &[u8],
    children: &[Vec<u8>],
) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(&0u16.to_le_bytes()); // wLength placeholder
    buf.extend_from_slice(&value_len_field.to_le_bytes());
    buf.extend_from_slice(&w_type.to_le_bytes());
    write_u16_slice(&mut buf, &utf16_nul(key));
    align4(&mut buf);
    if !value_bytes.is_empty() {
        buf.extend_from_slice(value_bytes);
        if !children.is_empty() {
            align4(&mut buf);
        }
    }
    for (i, child) in children.iter().enumerate() {
        align4(&mut buf);
        buf.extend_from_slice(child);
        if i + 1 < children.len() {
            align4(&mut buf);
        }
    }
    let total_len = buf.len() as u16;
    buf[0..2].copy_from_slice(&total_len.to_le_bytes());
    buf
}

fn build_version_info(ver: (u16, u16, u16, u16), strings: &[(&str, &str)]) -> Vec<u8> {
    let file_ver_ms = ((ver.0 as u32) << 16) | (ver.1 as u32);
    let file_ver_ls = ((ver.2 as u32) << 16) | (ver.3 as u32);

    // VS_FIXEDFILEINFO (52 bytes)
    let mut fixed = Vec::with_capacity(52);
    for word in [
        0xFEEF_04BDu32, // dwSignature
        0x0001_0000u32, // dwStrucVersion
        file_ver_ms,    // dwFileVersionMS
        file_ver_ls,    // dwFileVersionLS
        file_ver_ms,    // dwProductVersionMS
        file_ver_ls,    // dwProductVersionLS
        0x0000_003Fu32, // dwFileFlagsMask
        0x0000_0000u32, // dwFileFlags
        0x0004_0004u32, // dwFileOS (VOS_NT_WINDOWS32)
        0x0000_0001u32, // dwFileType (VFT_APP)
        0x0000_0000u32, // dwFileSubtype
        0x0000_0000u32, // dwFileDateMS
        0x0000_0000u32, // dwFileDateLS
    ] {
        fixed.extend_from_slice(&word.to_le_bytes());
    }

    let mut string_children = Vec::with_capacity(strings.len());
    for &(k, v) in strings {
        let val_u16 = utf16_nul(v);
        let mut val_bytes = Vec::with_capacity(val_u16.len() * 2);
        write_u16_slice(&mut val_bytes, &val_u16);
        // For wType == 1 (text), wValueLength is the number of UTF-16 code units incl. NUL.
        string_children.push(build_ver_block(k, 1, val_u16.len() as u16, &val_bytes, &[]));
    }

    let string_table = build_ver_block("080404b0", 1, 0, &[], &string_children);
    let string_file_info = build_ver_block("StringFileInfo", 1, 0, &[], &[string_table]);

    let mut trans_bytes = Vec::with_capacity(4);
    trans_bytes.extend_from_slice(&0x0804u16.to_le_bytes()); // zh-CN
    trans_bytes.extend_from_slice(&0x04B0u16.to_le_bytes()); // Unicode (1200)
    let translation = build_ver_block("Translation", 0, 4, &trans_bytes, &[]);
    let var_file_info = build_ver_block("VarFileInfo", 1, 0, &[], &[translation]);

    build_ver_block(
        "VS_VERSION_INFO",
        0,
        fixed.len() as u16,
        &fixed,
        &[string_file_info, var_file_info],
    )
}

fn write_res_entry(out: &mut Vec<u8>, res_type: u16, res_name: u16, data: &[u8]) {
    let data_size = data.len() as u32;
    let header_size: u32 = 32;
    out.extend_from_slice(&data_size.to_le_bytes());
    out.extend_from_slice(&header_size.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&res_type.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&res_name.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&MEM_FLAGS.to_le_bytes()); // MemoryFlags
    out.extend_from_slice(&0u16.to_le_bytes()); // LanguageId
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    out.extend_from_slice(data);
    align4(out);
}

fn build_res_from_ico(ico: &[u8]) -> Result<Vec<u8>, String> {
    if ico.len() < 6 {
        return Err("ICO buffer too short".to_string());
    }
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    if reserved != 0 || ico_type != 1 || count == 0 {
        return Err("Invalid ICO header".to_string());
    }
    let dir_end = 6usize
        .checked_add(count.checked_mul(16).ok_or("ICO count overflow")?)
        .ok_or("ICO dir overflow")?;
    if ico.len() < dir_end {
        return Err("ICO directory truncated".to_string());
    }

    let mut res = Vec::with_capacity(ico.len() + 1024);
    // Standard 32-byte null resource header for 32-bit .res files.
    for word in [0u32, 32u32, 0x0000_FFFFu32, 0x0000_FFFFu32, 0, 0, 0, 0] {
        res.extend_from_slice(&word.to_le_bytes());
    }

    let mut group = Vec::with_capacity(6 + count * 14);
    group.extend_from_slice(&0u16.to_le_bytes());
    group.extend_from_slice(&1u16.to_le_bytes());
    group.extend_from_slice(&(count as u16).to_le_bytes());

    for i in 0..count {
        let base = 6 + i * 16;
        let entry = &ico[base..base + 16];
        let size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        let end = offset.checked_add(size).ok_or("ICO entry offset overflow")?;
        if end > ico.len() || size == 0 {
            return Err(format!("ICO entry {i} out of bounds"));
        }
        let icon_id = u16::try_from(i + 1).map_err(|_| "Too many ICO entries")?;
        write_res_entry(&mut res, RT_ICON, icon_id, &ico[offset..end]);

        // GRPICONDIRENTRY = first 12 bytes of ICONDIRENTRY + u16 nID
        group.extend_from_slice(&entry[..12]);
        group.extend_from_slice(&icon_id.to_le_bytes());
    }

    write_res_entry(&mut res, RT_GROUP_ICON, APP_ICON_GROUP_ID, &group);
    Ok(res)
}
