//! 设备能力校验与锁小区指令构造（供 RealBackend 与 MockBackend 共用）。

use crate::device::DeviceProfile;

/// 构造小区锁定（或解锁）的主指令及 4G 兼容回退指令。
/// RM502Q-AE / RM520N 4G 锁小区均优先使用 `common/4g`，若旧/特制固件拒绝再回退 `common/lte`。
pub fn build_cell_lock_commands(
    profile: &DeviceProfile,
    tech: &str,
    pci: u32,
    earfcn: u32,
    band: Option<u32>,
    enable: bool,
) -> Result<(String, Option<String>), String> {
    let lte_primary = profile.lte_cell_lock_mode;
    let lte_fallback = if lte_primary == "common/4g" {
        "common/lte"
    } else {
        "common/4g"
    };

    if !enable {
        if tech.eq_ignore_ascii_case("5g") {
            Ok(("AT+QNWLOCK=\"common/5g\",0".to_string(), None))
        } else {
            Ok((
                format!("AT+QNWLOCK=\"{}\",0", lte_primary),
                Some(format!("AT+QNWLOCK=\"{}\",0", lte_fallback)),
            ))
        }
    } else if tech.eq_ignore_ascii_case("5g") {
        let b = band.ok_or_else(|| "5G 锁小区必须提供 Band".to_string())?;
        let scs = profile.nr_cell_lock_scs(b);
        Ok((
            format!("AT+QNWLOCK=\"common/5g\",{},{},{},{}", pci, earfcn, scs, b),
            None,
        ))
    } else {
        Ok((
            format!("AT+QNWLOCK=\"{}\",1,{},{}", lte_primary, earfcn, pci),
            Some(format!(
                "AT+QNWLOCK=\"{}\",1,{},{}",
                lte_fallback, earfcn, pci
            )),
        ))
    }
}

/// 从冒号分隔的频段列表中剔除指定频段（用于恢复全频段时的固件兼容回退）。
pub(crate) fn strip_band_from_list(bands: &str, target: &str) -> Option<String> {
    let parts: Vec<&str> = bands.split(':').filter(|&b| b != target).collect();
    if parts.is_empty() || parts.len() == bands.split(':').count() {
        None
    } else {
        Some(parts.join(":"))
    }
}

/// 校验 USB 网络模式是否受当前模组支持
pub fn validate_usb_net_mode(profile: &DeviceProfile, mode: u8) -> Result<(), String> {
    if !profile.supported_usb_modes.contains(&mode) {
        let supported: Vec<String> = profile
            .supported_usb_modes
            .iter()
            .map(|m| m.to_string())
            .collect();
        return Err(format!(
            "当前模组 ({}) 不支持 USB 模式 {}，支持值: [{}]",
            profile.name,
            mode,
            supported.join(", ")
        ));
    }
    Ok(())
}

/// 校验 SIM 卡槽切换是否受当前模组支持
pub fn validate_sim_slot(profile: &DeviceProfile, slot: u32) -> Result<(), String> {
    if !matches!(slot, 1 | 2) {
        return Err(format!("无效的 SIM 卡槽，仅支持 1/2: {}", slot));
    }
    if !profile.dual_sim && slot != 1 {
        return Err(format!(
            "当前模组 ({}) 仅支持单 SIM 卡槽 (SIM 1)",
            profile.name
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::{PROFILE_RM502Q, PROFILE_RM520N};

    #[test]
    fn cell_lock_rm502q_4g_uses_common_4g_with_lte_fallback() {
        let (primary, fallback) =
            build_cell_lock_commands(&PROFILE_RM502Q, "lte", 251, 1474, None, true).unwrap();
        assert_eq!(primary, "AT+QNWLOCK=\"common/4g\",1,1474,251");
        assert_eq!(
            fallback.as_deref(),
            Some("AT+QNWLOCK=\"common/lte\",1,1474,251")
        );

        let (unlock_p, unlock_fb) =
            build_cell_lock_commands(&PROFILE_RM502Q, "lte", 0, 0, None, false).unwrap();
        assert_eq!(unlock_p, "AT+QNWLOCK=\"common/4g\",0");
        assert_eq!(unlock_fb.as_deref(), Some("AT+QNWLOCK=\"common/lte\",0"));
    }

    #[test]
    fn cell_lock_rm502q_5g_scs_for_fdd_and_tdd() {
        let (cmd_n71, _) =
            build_cell_lock_commands(&PROFILE_RM502Q, "5g", 100, 125000, Some(71), true).unwrap();
        assert_eq!(cmd_n71, "AT+QNWLOCK=\"common/5g\",100,125000,15,71");

        let (cmd_n78, _) =
            build_cell_lock_commands(&PROFILE_RM502Q, "5g", 200, 627264, Some(78), true).unwrap();
        assert_eq!(cmd_n78, "AT+QNWLOCK=\"common/5g\",200,627264,30,78");
    }

    #[test]
    fn usb_net_mode_validation_rejects_sdx62_ncm_on_rm502q() {
        assert!(validate_usb_net_mode(&PROFILE_RM502Q, 0).is_ok());
        assert!(validate_usb_net_mode(&PROFILE_RM502Q, 1).is_ok());
        assert!(validate_usb_net_mode(&PROFILE_RM502Q, 2).is_ok());
        assert!(validate_usb_net_mode(&PROFILE_RM502Q, 3).is_ok());
        // RM502Q-AE 不支持 SDX62 的 mode 5 (NCM)
        assert!(validate_usb_net_mode(&PROFILE_RM502Q, 5).is_err());
        // RM520N 支持 mode 5
        assert!(validate_usb_net_mode(&PROFILE_RM520N, 5).is_ok());
    }

    #[test]
    fn sim_slot_validation_enforces_single_sim_on_rm502q() {
        assert!(validate_sim_slot(&PROFILE_RM502Q, 1).is_ok());
        assert!(validate_sim_slot(&PROFILE_RM502Q, 2).is_err());
        assert!(validate_sim_slot(&PROFILE_RM520N, 2).is_ok());
    }

    #[test]
    fn strip_band_from_list_removes_optional_band() {
        assert_eq!(
            strip_band_from_list("1:25:28:41", "25").as_deref(),
            Some("1:28:41")
        );
        assert_eq!(
            strip_band_from_list("43:46:48", "46").as_deref(),
            Some("43:48")
        );
        assert_eq!(strip_band_from_list("1:3:5", "46"), None);
    }
}
