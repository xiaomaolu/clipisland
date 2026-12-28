use flate2::read::DeflateDecoder;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::io::Read;
use std::path::PathBuf;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const GITHUB_REPO: &str = "xiaomaolu/clipisland";
pub const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/xiaomaolu/clipisland/releases/latest";
pub const RELEASES_PAGE_URL: &str = "https://github.com/xiaomaolu/clipisland/releases";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub version: String,
    pub release_notes: String,
    pub html_url: String,
    pub asset_name: String,
    pub download_url: String,
    pub asset_size: u64,
    pub is_zip: bool,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    UpToDate {
        checked_at: String,
    },
    Available(ReleaseInfo),
    Downloading {
        version: String,
        downloaded: u64,
        total: u64,
    },
    Applying {
        version: String,
    },
    ReadyToRestart {
        version: String,
        staged_exe: PathBuf,
    },
    Error(String),
}

impl UpdateState {
    pub fn has_available_update(&self) -> bool {
        matches!(
            self,
            UpdateState::Available(_)
                | UpdateState::Downloading { .. }
                | UpdateState::ReadyToRestart { .. }
        )
    }
}

/// Parses a SemVer-like string (`"v0.5.0"`, `"0.4.1"`, `"0.5.0-beta.1"`) into `(major, minor, patch, is_prerelease)`.
pub fn parse_version_tuple(raw: &str) -> Option<(u32, u32, u32, bool)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() {
        return None;
    }
    let (core, pre) = match trimmed.split_once('-') {
        Some((c, p)) => (c, !p.is_empty()),
        None => (trimmed, false),
    };
    let core = core.split('+').next().unwrap_or(core);
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    Some((major, minor, patch, pre))
}

pub fn compare_versions(a: &str, b: &str) -> Ordering {
    match (parse_version_tuple(a), parse_version_tuple(b)) {
        (Some((am, an, ap, apre)), Some((bm, bn, bp, bpre))) => {
            (am, an, ap).cmp(&(bm, bn, bp)).then_with(|| {
                // Release (false) is newer than prerelease (true) for the same M.m.p
                bpre.cmp(&apre)
            })
        }
        _ => a.cmp(b),
    }
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    compare_versions(candidate, current) == Ordering::Greater
}

pub const MANIFEST_URL: &str =
    "https://github.com/xiaomaolu/clipisland/releases/latest/download/latest.json";
pub const LATEST_PAGE: &str = "https://github.com/xiaomaolu/clipisland/releases/latest";

fn stable_version(tag: &str) -> Result<&str, String> {
    let version = tag.strip_prefix('v').unwrap_or(tag);
    if version.split('.').count() != 3
        || !version
            .split('.')
            .all(|n| n.bytes().all(|b| b.is_ascii_digit()) && n.parse::<u32>().is_ok())
    {
        return Err("无效的正式版本号".into());
    }
    Ok(version)
}

/// Never interpret a sign-in redirect, an arbitrary Location or HTML as an update.
fn from_location(
    location: &str,
    current: &str,
    probe: &mut impl FnMut(&str) -> Result<u64, String>,
) -> Result<ReleaseInfo, String> {
    let prefix = format!("{RELEASES_PAGE_URL}/tag/");
    let relative = format!("/{GITHUB_REPO}/releases/tag/");
    let tag = location
        .strip_prefix(&prefix)
        .or_else(|| location.strip_prefix(&relative))
        .ok_or("发布页未指向本仓库的版本")?;
    let version = stable_version(tag)?;
    for suffix in [".exe", "-portable.zip"] {
        let asset_name = format!("ClipIsland-{version}-win-x64{suffix}");
        let download_url = format!("{RELEASES_PAGE_URL}/download/{tag}/{asset_name}");
        let asset_size = if is_newer_version(current, version) {
            let Ok(size) = probe(&download_url) else {
                continue;
            };
            size
        } else {
            0
        };
        return Ok(ReleaseInfo {
            version: version.into(),
            tag_name: tag.into(),
            html_url: format!("{prefix}{tag}"),
            asset_name,
            download_url,
            asset_size,
            is_zip: suffix.ends_with("zip"),
            release_notes: "详情见 GitHub 发布页".into(),
            sha256: None,
        });
    }
    Err("发布页暂无可用的 Windows 更新包".into())
}

/// The first two sources do not consume the REST API quota. Stop on the first valid
/// result, including when the installed version is already current.
pub fn discover_release(
    current: &str,
    mut fetch: impl FnMut(&str) -> Result<String, String>,
    mut probe: impl FnMut(&str) -> Result<u64, String>,
) -> Result<ReleaseInfo, String> {
    if let Ok(info) = fetch(MANIFEST_URL).and_then(|body| parse_github_release(&body)) {
        if info.sha256.is_some() && info.asset_size > 0 {
            return Ok(info);
        }
    }
    if let Ok(info) = fetch(LATEST_PAGE).and_then(|url| from_location(&url, current, &mut probe)) {
        return Ok(info);
    }
    fetch(LATEST_RELEASE_API).and_then(|body| parse_github_release(&body))
}

impl ReleaseInfo {
    pub fn verify_download(&self, data: &[u8]) -> Result<(), String> {
        if self.asset_size != 0 && data.len() as u64 != self.asset_size {
            return Err("更新包大小不符，已停止更新".into());
        }
        if let Some(expected) = &self.sha256 {
            if !hex::encode(Sha256::digest(data)).eq_ignore_ascii_case(expected) {
                return Err("更新包 SHA-256 校验失败，已停止更新".into());
            }
        }
        Ok(())
    }
}

/// Parses GitHub `/releases/latest` JSON and selects the best Windows x64 update asset
/// (direct `clipisland.exe` if present, otherwise `ClipIsland-*-win-x64-portable.zip`).
pub fn parse_github_release(json_body: &str) -> Result<ReleaseInfo, String> {
    let root: Value =
        serde_json::from_str(json_body).map_err(|e| format!("解析发布信息失败: {e}"))?;
    let tag_name = root
        .get("tag_name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "发布信息缺少 tag_name".to_string())?
        .to_string();
    let version = stable_version(&tag_name)?.to_string();
    let html_url = format!("{RELEASES_PAGE_URL}/tag/{tag_name}");

    let raw_notes = root
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let release_notes = if raw_notes.is_empty() {
        "详情见 GitHub 发布页".to_owned()
    } else {
        summarize_release_notes(raw_notes)
    };

    let assets = root
        .get("assets")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "该版本尚未上传 Windows 安装包".to_string())?;

    let mut exe_asset: Option<(&str, &str, u64)> = None;
    let mut zip_asset: Option<(&str, &str, u64)> = None;

    for a in assets {
        let Some(name) = a.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(url) = a.get("browser_download_url").and_then(|v| v.as_str()) else {
            continue;
        };
        if name.contains(['/', '\\', '?', '#', '%'])
            || url != format!("{RELEASES_PAGE_URL}/download/{tag_name}/{name}")
        {
            continue;
        }
        let size = a.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
        let lower = name.to_ascii_lowercase();
        if lower == "clipisland.exe" || (lower.starts_with("clipisland") && lower.ends_with(".exe"))
        {
            exe_asset = Some((name, url, size));
        } else if lower.ends_with("-win-x64-portable.zip")
            || (lower.contains("clipisland") && lower.ends_with(".zip"))
        {
            zip_asset = Some((name, url, size));
        }
    }

    let (asset_name, download_url, asset_size, is_zip) = if let Some((n, u, s)) = exe_asset {
        (n.to_string(), u.to_string(), s, false)
    } else if let Some((n, u, s)) = zip_asset {
        (n.to_string(), u.to_string(), s, true)
    } else {
        return Err(format!("版本 {tag_name} 中未找到 Windows x64 更新包"));
    };

    let sha256 = assets
        .iter()
        .find(|a| a["browser_download_url"].as_str() == Some(&download_url))
        .and_then(|a| a["digest"].as_str())
        .map(|digest| {
            digest
                .strip_prefix("sha256:")
                .filter(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
                .map(str::to_owned)
                .ok_or("更新包校验值无效")
        })
        .transpose()?;

    Ok(ReleaseInfo {
        sha256,
        tag_name,
        version,
        release_notes,
        html_url,
        asset_name,
        download_url,
        asset_size,
        is_zip,
    })
}

fn summarize_release_notes(body: &str) -> String {
    if body.is_empty() {
        return "包含性能优化与体验改进。".to_string();
    }
    let cleaned: Vec<String> = body
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with("<!--"))
        .map(|l| {
            l.trim_start_matches(['#', '*', '-', ' '])
                .trim()
                .to_string()
        })
        .filter(|l| !l.is_empty())
        .take(3)
        .collect();
    if cleaned.is_empty() {
        "包含性能优化与体验改进。".to_string()
    } else {
        let joined = cleaned.join(" · ");
        if joined.chars().count() > 140 {
            let short: String = joined.chars().take(139).collect();
            format!("{short}…")
        } else {
            joined
        }
    }
}

/// Pure-Rust ZIP extractor that locates and inflates `clipisland.exe` from a standard ZIP archive
/// (supporting Stored method 0 and Deflate method 8) with zero external tools or DLLs.
pub fn extract_exe_from_zip(zip_bytes: &[u8]) -> Result<Vec<u8>, String> {
    const EOCD_SIG: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
    const CD_SIG: [u8; 4] = [0x50, 0x4b, 0x01, 0x02];
    const LFH_SIG: [u8; 4] = [0x50, 0x4b, 0x03, 0x04];

    if zip_bytes.len() < 22 {
        return Err("更新压缩包已损坏（文件过小）".to_string());
    }

    // Locate End of Central Directory (within last 64 KB + 22 bytes)
    let search_start = zip_bytes.len().saturating_sub(65_557);
    let mut eocd_pos = None;
    for pos in (search_start..=zip_bytes.len() - 22).rev() {
        if zip_bytes[pos..pos + 4] == EOCD_SIG {
            eocd_pos = Some(pos);
            break;
        }
    }
    let eocd = eocd_pos.ok_or_else(|| "更新压缩包格式无效（未找到目录尾）".to_string())?;
    let total_entries = read_u16_le(zip_bytes, eocd + 10)? as usize;
    let cd_size = read_u32_le(zip_bytes, eocd + 12)? as usize;
    let cd_offset = read_u32_le(zip_bytes, eocd + 16)? as usize;

    if cd_offset
        .checked_add(cd_size)
        .is_none_or(|end| end > zip_bytes.len())
    {
        return Err("更新压缩包目录越界".to_string());
    }

    let mut cur = cd_offset;
    for _ in 0..total_entries {
        if cur + 46 > zip_bytes.len() || zip_bytes[cur..cur + 4] != CD_SIG {
            return Err("更新压缩包中央目录损坏".to_string());
        }
        let method = read_u16_le(zip_bytes, cur + 10)?;
        let comp_size = read_u32_le(zip_bytes, cur + 20)? as usize;
        let uncomp_size = read_u32_le(zip_bytes, cur + 24)? as usize;
        let name_len = read_u16_le(zip_bytes, cur + 28)? as usize;
        let extra_len = read_u16_le(zip_bytes, cur + 30)? as usize;
        let comment_len = read_u16_le(zip_bytes, cur + 32)? as usize;
        let local_offset = read_u32_le(zip_bytes, cur + 42)? as usize;

        let name_start = cur + 46;
        let name_end = name_start + name_len;
        if name_end > zip_bytes.len() {
            return Err("更新压缩包文件名越界".to_string());
        }
        let name = String::from_utf8_lossy(&zip_bytes[name_start..name_end]);
        let lower = name.replace('\\', "/").to_ascii_lowercase();
        let is_target = lower == "clipisland.exe" || lower.ends_with("/clipisland.exe");

        if is_target {
            if local_offset + 30 > zip_bytes.len()
                || zip_bytes[local_offset..local_offset + 4] != LFH_SIG
            {
                return Err("更新压缩包本地文件头损坏".to_string());
            }
            let lfh_name_len = read_u16_le(zip_bytes, local_offset + 26)? as usize;
            let lfh_extra_len = read_u16_le(zip_bytes, local_offset + 28)? as usize;
            let data_start = local_offset + 30 + lfh_name_len + lfh_extra_len;
            let data_end = data_start
                .checked_add(comp_size)
                .ok_or_else(|| "更新压缩包数据大小溢出".to_string())?;
            if data_end > zip_bytes.len() {
                return Err("更新压缩包数据段截断".to_string());
            }
            // Guard against zip-bomb payloads (> 64 MB exe is impossible for native ClipIsland)
            if uncomp_size > 64 * 1024 * 1024 {
                return Err("更新文件体积异常".to_string());
            }

            let compressed = &zip_bytes[data_start..data_end];
            let out = match method {
                0 => compressed.to_vec(),
                8 => {
                    let mut dec = DeflateDecoder::new(compressed);
                    let mut buf = Vec::with_capacity(uncomp_size.min(16 * 1024 * 1024));
                    dec.read_to_end(&mut buf)
                        .map_err(|e| format!("解压更新包失败: {e}"))?;
                    buf
                }
                other => return Err(format!("不支持的压缩算法: {other}")),
            };
            validate_pe_binary(&out)?;
            return Ok(out);
        }

        cur = name_end + extra_len + comment_len;
    }

    Err("更新压缩包中未找到 clipisland.exe".to_string())
}

/// Validates that a downloaded executable starts with the Windows PE `MZ` magic header.
pub fn validate_pe_binary(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 64 || &bytes[0..2] != b"MZ" {
        return Err("下载的程序文件校验失败（非有效 Windows 可执行文件）".to_string());
    }
    Ok(())
}

fn read_u16_le(buf: &[u8], off: usize) -> Result<u16, String> {
    let slice = buf
        .get(off..off + 2)
        .ok_or_else(|| "ZIP 读取越界".to_string())?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(buf: &[u8], off: usize) -> Result<u32, String> {
    let slice = buf
        .get(off..off + 4)
        .ok_or_else(|| "ZIP 读取越界".to_string())?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::DeflateEncoder;
    use flate2::Compression;
    use std::io::Write;

    #[test]
    #[ignore = "Requires the workflow's packaged EXE, ZIP and latest.json"]
    fn verify_packaged_release() {
        let dir = PathBuf::from(std::env::var_os("CLIPISLAND_DIST").unwrap());
        let manifest = std::fs::read_to_string(dir.join("latest.json")).unwrap();
        let exe = discover_release(
            "0.5.1",
            |url| {
                assert_eq!(url, MANIFEST_URL);
                Ok(manifest.clone())
            },
            |_| unreachable!(),
        )
        .unwrap();
        assert!(!exe.is_zip);
        assert_eq!(exe.version, CURRENT_VERSION);
        let bytes = std::fs::read(dir.join(&exe.asset_name)).unwrap();
        exe.verify_download(&bytes).unwrap();
        validate_pe_binary(&bytes).unwrap();

        let mut root: Value = serde_json::from_str(&manifest).unwrap();
        root["assets"]
            .as_array_mut()
            .unwrap()
            .retain(|a| a["name"].as_str().unwrap().ends_with(".zip"));
        let zip = parse_github_release(&root.to_string()).unwrap();
        assert!(zip.is_zip && zip.sha256.is_some());
        let archive = std::fs::read(dir.join(zip.asset_name.clone())).unwrap();
        zip.verify_download(&archive).unwrap();
        assert!(extract_exe_from_zip(&archive).unwrap() == bytes);
    }

    fn fixture() -> String {
        serde_json::json!({
            "tag_name": "v0.5.3",
            "assets": [{
                "name": "ClipIsland-0.5.3-win-x64.exe",
                "browser_download_url": "https://github.com/xiaomaolu/clipisland/releases/download/v0.5.3/ClipIsland-0.5.3-win-x64.exe",
                "digest": format!("sha256:{}", hex::encode(Sha256::digest(b"test"))),
                "size": 4
            }]
        }).to_string()
    }

    #[test]
    fn valid_manifest_short_circuits_and_checks_the_package() {
        let info = discover_release(
            "0.5.1",
            |url| {
                assert_eq!(url, MANIFEST_URL);
                Ok(fixture())
            },
            |_| panic!("unexpected HEAD"),
        )
        .unwrap();
        assert!(info.verify_download(b"test").is_ok());
        assert!(info.verify_download(b"fake").is_err());
        assert!(info.verify_download(b"tes").is_err());
    }

    #[test]
    fn old_release_without_manifest_can_update_without_api() {
        let mut calls = vec![];
        let info = discover_release(
            "0.4.0",
            |url| {
                calls.push(url.to_owned());
                match url {
                    MANIFEST_URL => Err("404".into()),
                    LATEST_PAGE => Ok("/xiaomaolu/clipisland/releases/tag/v0.5.0".into()),
                    _ => panic!("API should not be used"),
                }
            },
            |url| {
                if url.ends_with("-portable.zip") {
                    Ok(123)
                } else {
                    Err("404".into())
                }
            },
        )
        .unwrap();
        assert!(info.is_zip);
        assert_eq!(info.asset_size, 123);
        assert_eq!(calls, [MANIFEST_URL, LATEST_PAGE]);
    }

    #[test]
    fn malformed_manifest_and_untrusted_or_unavailable_redirect_use_api_last() {
        for location in [
            "https://example.com/releases/tag/v0.5.1",
            "/xiaomaolu/clipisland/releases/tag/v0.5.1/extra",
            "https://github.com/xiaomaolu/clipisland/releases/tag/v0.5.1",
        ] {
            let mut calls = vec![];
            let info = discover_release(
                "0.5.0",
                |url| {
                    calls.push(url.to_owned());
                    Ok(match url {
                        MANIFEST_URL => "<html>".into(),
                        LATEST_PAGE => location.into(),
                        LATEST_RELEASE_API => fixture(),
                        _ => unreachable!(),
                    })
                },
                |url| {
                    assert!(url.starts_with(
                        "https://github.com/xiaomaolu/clipisland/releases/download/v0.5.1/"
                    ));
                    Err("404".into())
                },
            )
            .unwrap();
            assert_eq!(calls, [MANIFEST_URL, LATEST_PAGE, LATEST_RELEASE_API]);
            assert_eq!(info.version, "0.5.3");
        }
        assert!(parse_github_release(&fixture().replace("xiaomaolu", "someone")).is_err());
    }

    #[test]
    fn up_to_date_redirect_skips_probes_and_api() {
        let info = discover_release(
            "0.5.2",
            |url| match url {
                MANIFEST_URL => Err("timeout".into()),
                LATEST_PAGE => Ok(format!("{RELEASES_PAGE_URL}/tag/v0.5.2")),
                _ => unreachable!(),
            },
            |_| unreachable!(),
        )
        .unwrap();
        assert!(!is_newer_version("0.5.2", &info.version));
    }

    #[test]
    fn all_sources_failed_returns_final_diagnostic() {
        let result = discover_release("0.5.1", |url| Err(format!("{url} 403")), |_| unreachable!());
        assert_eq!(result.unwrap_err(), format!("{LATEST_RELEASE_API} 403"));
    }

    #[test]
    fn compares_semver_versions_correctly() {
        assert!(is_newer_version("0.4.0", "v0.5.0"));
        assert!(is_newer_version("0.4.0", "0.4.1"));
        assert!(is_newer_version("0.4.0", "1.0.0"));
        assert!(is_newer_version("0.5.0-beta.1", "0.5.0"));
        assert!(!is_newer_version("0.5.0", "0.5.0"));
        assert!(!is_newer_version("0.5.0", "v0.4.9"));
        assert!(!is_newer_version("0.5.0", "0.5.0-rc.1"));
    }

    #[test]
    fn parses_github_release_and_picks_windows_zip_asset() {
        let json = r###"{
            "tag_name": "v0.5.0",
            "html_url": "https://github.com/xiaomaolu/clipisland/releases/tag/v0.5.0",
            "body": "## What's Changed\n- 支持应用内热更新\n- 优化性能",
            "assets": [
                {
                    "name": "ClipIsland-0.5.0-win-x64-portable.zip",
                    "browser_download_url": "https://github.com/xiaomaolu/clipisland/releases/download/v0.5.0/ClipIsland-0.5.0-win-x64-portable.zip",
                    "size": 2800000
                }
            ]
        }"###;
        let info = parse_github_release(json).unwrap();
        assert_eq!(info.version, "0.5.0");
        assert!(info.is_zip);
        assert_eq!(info.asset_size, 2_800_000);
        assert!(info.release_notes.contains("支持应用内热更新"));
    }

    #[test]
    fn parses_github_release_prefers_standalone_exe_over_zip() {
        let json = r###"{
            "tag_name": "v0.5.1",
            "html_url": "https://github.com/xiaomaolu/clipisland/releases/tag/v0.5.1",
            "body": "Kubai Icons + standalone exe",
            "assets": [
                {
                    "name": "ClipIsland-0.5.1-win-x64-portable.zip",
                    "browser_download_url": "https://github.com/xiaomaolu/clipisland/releases/download/v0.5.1/ClipIsland-0.5.1-win-x64-portable.zip",
                    "size": 1500000
                },
                {
                    "name": "ClipIsland-0.5.1-win-x64.exe",
                    "browser_download_url": "https://github.com/xiaomaolu/clipisland/releases/download/v0.5.1/ClipIsland-0.5.1-win-x64.exe",
                    "size": 2850000
                }
            ]
        }"###;
        let info = parse_github_release(json).unwrap();
        assert_eq!(info.version, "0.5.1");
        assert!(!info.is_zip);
        assert_eq!(info.asset_name, "ClipIsland-0.5.1-win-x64.exe");
        assert_eq!(info.asset_size, 2_850_000);
    }

    #[test]
    fn extracts_deflated_clipisland_exe_from_zip() {
        let mut fake_pe = vec![0u8; 128];
        fake_pe[0] = b'M';
        fake_pe[1] = b'Z';
        fake_pe[64] = 0x42;

        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&fake_pe).unwrap();
        let comp = enc.finish().unwrap();

        let name = b"ClipIsland-0.5.0-win-x64/clipisland.exe";
        let mut zip = Vec::new();
        // Local File Header
        zip.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
        zip.extend_from_slice(&20u16.to_le_bytes()); // version
        zip.extend_from_slice(&0u16.to_le_bytes()); // flags
        zip.extend_from_slice(&8u16.to_le_bytes()); // deflate
        zip.extend_from_slice(&0u32.to_le_bytes()); // time/date
        zip.extend_from_slice(&0u32.to_le_bytes()); // crc32 (unused by reader)
        zip.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(fake_pe.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(name.len() as u16).to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes()); // extra
        zip.extend_from_slice(name);
        zip.extend_from_slice(&comp);

        let cd_offset = zip.len() as u32;
        // Central Directory Header
        zip.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&8u16.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(fake_pe.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(name.len() as u16).to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes()); // local header offset = 0
        zip.extend_from_slice(name);
        let cd_size = (zip.len() as u32) - cd_offset;

        // End of Central Directory
        zip.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&1u16.to_le_bytes());
        zip.extend_from_slice(&1u16.to_le_bytes());
        zip.extend_from_slice(&cd_size.to_le_bytes());
        zip.extend_from_slice(&cd_offset.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());

        let extracted = extract_exe_from_zip(&zip).unwrap();
        assert_eq!(extracted, fake_pe);
    }
}
