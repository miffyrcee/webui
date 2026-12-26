#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceVendor {
    Quectel,
    Mt5700,
}

impl DeviceVendor {
    pub fn as_str(&self) -> &'static str {
        match self {
            DeviceVendor::Quectel => "quectel",
            DeviceVendor::Mt5700 => "mt5700",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceId {
    Rm520n,
    Rm502q,
    Mt5700,
    Generic,
}

impl DeviceId {
    pub fn as_str(&self) -> &'static str {
        match self {
            DeviceId::Rm520n => "rm520n",
            DeviceId::Rm502q => "rm502q",
            DeviceId::Mt5700 => "mt5700",
            DeviceId::Generic => "generic",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct DeviceProfile {
    pub id: DeviceId,
    pub vendor: DeviceVendor,
    pub name: &'static str,
    /// 前端徽章简短标识（如 "RM520N" / "RM502Q-AE" / "MT5700M" / "5G MODEM"）
    pub badge: &'static str,
    pub cgmm_prefixes: &'static [&'static str],
    pub default_nr_bands: &'static str,
    pub default_lte_bands: &'static str,
    pub nr_cell_lock_scs_threshold: u32,
    /// 4G 锁小区子命令名：RM502Q-AE / RM520N 均为 "common/4g"（执行失败时再回退 "common/lte"）
    pub lte_cell_lock_mode: &'static str,
    pub has_eth_driver: bool,
    /// 是否支持双 SIM 卡槽切换（RM502Q-AE / MT5700M 硬件仅支持单卡槽）
    pub dual_sim: bool,
    /// 该模组支持的 AT+QCFG="usbnet" 数值列表（MT5700M 为空，不走 Quectel QCFG）
    pub supported_usb_modes: &'static [u8],
}

impl DeviceProfile {
    pub fn matches(&self, cgmm_response: &str) -> bool {
        let clean = cgmm_response.trim().to_uppercase();
        self.cgmm_prefixes
            .iter()
            .any(|prefix| clean.contains(&prefix.to_uppercase()))
    }

    pub fn is_mt5700(&self) -> bool {
        self.vendor == DeviceVendor::Mt5700
    }

    /// 根据 NR 频段号推导 5G 小区锁定的子载波间隔 (SCS, kHz)。
    /// 低频 FDD (<= threshold) 以及北美/全球 FDD 频段 n66/n70/n71 使用 15 kHz，
    /// 其余高频 TDD 频段（如 n38/n40/n41/n48/n77/n78/n79）使用 30 kHz。
    pub fn nr_cell_lock_scs(&self, band: u32) -> u32 {
        if band <= self.nr_cell_lock_scs_threshold || matches!(band, 66 | 70 | 71) {
            15
        } else {
            30
        }
    }

    /// 序列化供前端消费的设备能力快照（用于动态渲染徽章、频段、USB 模式、SIM 卡槽与网口卡片）
    pub fn to_client_json(&self) -> serde_json::Value {
        let nr_bands: Vec<&str> = self
            .default_nr_bands
            .split(':')
            .filter(|s| !s.is_empty())
            .collect();
        let lte_bands: Vec<&str> = self
            .default_lte_bands
            .split(':')
            .filter(|s| !s.is_empty())
            .collect();
        serde_json::json!({
            "id": self.id.as_str(),
            "vendor": self.vendor.as_str(),
            "name": self.name,
            "badge": self.badge,
            "nr_bands": nr_bands,
            "lte_bands": lte_bands,
            "has_eth_driver": self.has_eth_driver,
            "dual_sim": self.dual_sim,
            "supported_usb_modes": self.supported_usb_modes,
        })
    }
}

// ---------------------------------------------------------------------------
// 静态设备注册表
// ---------------------------------------------------------------------------

/// RM520N / RG520N 系列 (高通 SDX62, 3GPP Rel-16)
pub static PROFILE_RM520N: DeviceProfile = DeviceProfile {
    id: DeviceId::Rm520n,
    vendor: DeviceVendor::Quectel,
    name: "RM520N / RG520N Series",
    badge: "RM520N",
    cgmm_prefixes: &["RM520N", "RG520N"],
    default_nr_bands: "1:2:3:5:7:8:12:13:14:18:20:25:26:28:29:30:38:40:41:48:66:70:71:75:76:77:78:79",
    default_lte_bands: "1:2:3:4:5:7:8:12:13:14:17:18:19:20:25:26:28:29:30:32:34:38:39:40:41:42:43:48:66:71",
    nr_cell_lock_scs_threshold: 28,
    lte_cell_lock_mode: "common/4g",
    has_eth_driver: true,
    dual_sim: true,
    supported_usb_modes: &[0, 1, 2, 3, 5],
};

/// RM502Q-AE / RM502Q 系列 (高通 SDX55, 3GPP Rel-15)
pub static PROFILE_RM502Q: DeviceProfile = DeviceProfile {
    id: DeviceId::Rm502q,
    vendor: DeviceVendor::Quectel,
    name: "RM502Q-AE",
    badge: "RM502Q-AE",
    cgmm_prefixes: &["RM502Q", "RG502Q"],
    default_nr_bands: "1:2:3:5:7:8:12:20:25:28:38:40:41:48:66:71:77:78:79",
    default_lte_bands: "1:2:3:4:5:7:8:12:13:14:17:18:19:20:25:26:28:29:30:32:34:38:39:40:41:42:43:46:48:66:71",
    nr_cell_lock_scs_threshold: 28,
    lte_cell_lock_mode: "common/4g",
    has_eth_driver: false,
    dual_sim: false,
    supported_usb_modes: &[0, 1, 2, 3],
};

/// TD Tech 鼎桥 MT5700 / MT5700M-CN / Huawei MH5000 系列 (巴龙平台, AT^ 指令集)
pub static PROFILE_MT5700: DeviceProfile = DeviceProfile {
    id: DeviceId::Mt5700,
    vendor: DeviceVendor::Mt5700,
    name: "MT5700M / MH5000 Series",
    badge: "MT5700M",
    cgmm_prefixes: &["MT5700", "MH5000"],
    default_nr_bands: "1:3:5:8:28:38:41:77:78:79",
    default_lte_bands: "1:3:5:8:34:38:39:40:41",
    nr_cell_lock_scs_threshold: 28,
    lte_cell_lock_mode: "common/4g",
    has_eth_driver: false,
    dual_sim: false,
    supported_usb_modes: &[],
};

/// 通用/降级 Quectel Profile (未知模组时使用)
pub static PROFILE_GENERIC: DeviceProfile = DeviceProfile {
    id: DeviceId::Generic,
    vendor: DeviceVendor::Quectel,
    name: "Generic Quectel Module",
    badge: "5G MODEM",
    cgmm_prefixes: &[],
    // 保持与旧版硬编码 NR 频段一致，确保未知模组降级后有完整的基础覆盖
    default_nr_bands: "1:2:3:5:7:8:12:20:25:28:38:40:41:48:66:71:77:78:79",
    default_lte_bands: "1:3:5:8:34:38:39:40:41",
    nr_cell_lock_scs_threshold: 28,
    lte_cell_lock_mode: "common/4g",
    has_eth_driver: false,
    dual_sim: true,
    supported_usb_modes: &[0, 1, 2, 3, 4, 5],
};

/// 包含所有已知设备的列表（查找顺序：先匹配先返回）
pub static ALL_PROFILES: &[&DeviceProfile] = &[&PROFILE_RM520N, &PROFILE_RM502Q, &PROFILE_MT5700];

/// 根据 AT+CGMM / AT+CGMR 返回值查找匹配的 DeviceProfile
pub fn lookup_profile(cgmm_response: &str) -> &'static DeviceProfile {
    ALL_PROFILES
        .iter()
        .find(|p| p.matches(cgmm_response))
        .copied()
        .unwrap_or(&PROFILE_GENERIC)
}

// ---------------------------------------------------------------------------
// 单元测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_profile_matching_rm520n_gl() {
        let p = lookup_profile("RM520N-GL");
        assert_eq!(p.id, DeviceId::Rm520n);
    }

    #[test]
    fn test_profile_matching_rg520n() {
        let p = lookup_profile("RG520NGLAA-m4g");
        assert_eq!(p.id, DeviceId::Rm520n);
    }

    #[test]
    fn test_profile_matching_rm502q_ae() {
        let p = lookup_profile("RM502Q-AE");
        assert_eq!(p.id, DeviceId::Rm502q);
        assert_eq!(p.badge, "RM502Q-AE");
        assert!(!p.has_eth_driver);
        assert!(!p.dual_sim);
        assert_eq!(p.lte_cell_lock_mode, "common/4g");
        assert_eq!(p.supported_usb_modes, &[0, 1, 2, 3]);
    }

    #[test]
    fn test_profile_matching_rm502q_full() {
        let p = lookup_profile("RM502QAEAR11A02M4G");
        assert_eq!(p.id, DeviceId::Rm502q);
    }

    #[test]
    fn test_profile_matching_with_leading_urc() {
        let resp = "RDY\r\n+QIND: SMS DONE\r\nRM502Q-AE\r\nOK\r\n";
        let p = lookup_profile(resp);
        assert_eq!(p.id, DeviceId::Rm502q);
    }

    #[test]
    fn test_profile_matching_fallback() {
        let p = lookup_profile("UNKNOWN_MODULE");
        assert_eq!(p.id, DeviceId::Generic);
        // 验证降级 profile 包含完整的默认频段（向后兼容）
        assert!(p.default_nr_bands.contains("77:78:79"));
        assert!(p.default_nr_bands.contains("1:2:3:5"));
        assert_eq!(p.nr_cell_lock_scs_threshold, 28);
    }

    #[test]
    fn test_scs_threshold_rm502q() {
        let p = lookup_profile("RM502Q-AE");
        assert_eq!(p.nr_cell_lock_scs_threshold, 28);
        assert_eq!(p.nr_cell_lock_scs(1), 15);
        assert_eq!(p.nr_cell_lock_scs(28), 15);
        // FDD 高编号频段 n66/n71 必须使用 15kHz，不可误判为 30kHz TDD
        assert_eq!(p.nr_cell_lock_scs(66), 15);
        assert_eq!(p.nr_cell_lock_scs(71), 15);
        assert_eq!(p.nr_cell_lock_scs(41), 30);
        assert_eq!(p.nr_cell_lock_scs(78), 30);
    }

    #[test]
    fn test_profile_to_client_json() {
        let json = PROFILE_RM502Q.to_client_json();
        assert_eq!(json["id"], "rm502q");
        assert_eq!(json["badge"], "RM502Q-AE");
        assert_eq!(json["has_eth_driver"], false);
        assert_eq!(json["dual_sim"], false);
        assert!(
            json["nr_bands"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "78")
        );
        assert!(
            json["lte_bands"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "46")
        );
    }

    #[test]
    fn test_profile_matching_mt5700() {
        let p = lookup_profile("MT5700M-CN");
        assert_eq!(p.id, DeviceId::Mt5700);
        assert!(p.is_mt5700());
        assert_eq!(p.badge, "MT5700M");
        assert!(!p.has_eth_driver);
        assert!(!p.dual_sim);
        assert!(p.supported_usb_modes.is_empty());

        let p2 = lookup_profile("MH5000-82M");
        assert_eq!(p2.id, DeviceId::Mt5700);
    }
}
