//! AT 响应解析单元测试。

use super::*;
use super::radio::{decode_lte_bandwidth, decode_nr_bandwidth};


    #[test]
    fn test_parse_cpin() {
        let result = parse_single_line("+CPIN: READY");
        assert!(matches!(result, Some(ParsedLine::Cpin(ref r)) if r.status == "READY"));
    }

    #[test]
    fn test_parse_quimslot() {
        let result = parse_single_line("+QUIMSLOT: 1");
        assert!(matches!(result, Some(ParsedLine::Quimslot(ref r)) if r.slot == 1));
    }

    #[test]
    fn test_parse_qspn() {
        let result = parse_single_line("+QSPN: \"CHN-UNICOM\",\"CHN-UNICOM\",\"CHN-UNICOM\",2");
        assert!(matches!(result, Some(ParsedLine::Qspn(ref r)) if r.fnn == "CHN-UNICOM"));
    }

    #[test]
    fn test_parse_cops() {
        let result = parse_single_line(r#"+COPS: 0,0,"CHN-UNICOM",13"#);
        assert!(
            matches!(result, Some(ParsedLine::Cops(ref r)) if r.oper.as_deref() == Some("CHN-UNICOM"))
        );
    }

    #[test]
    fn test_parse_gdcont() {
        let result = parse_single_line("+CGDCONT: 1,\"IP\",\"3gnet\",\"\",0,0");
        assert!(
            matches!(result, Some(ParsedLine::Cgdcont(ref r)) if r.cid == 1 && r.apn == "3gnet")
        );
    }

    #[test]
    fn test_parse_qgdnrcnt() {
        let result = parse_single_line("+QGDNRCNT: 123456,789012");
        assert!(
            matches!(result, Some(ParsedLine::TrafficStats(ref r)) if r.tx_bytes == 123456 && r.rx_bytes == 789012)
        );
    }

    #[test]
    fn test_parse_qgdat() {
        let result = parse_single_line("+QGDAT: \"123456\",\"789012\"");
        assert!(
            matches!(result, Some(ParsedLine::TrafficStats(ref r)) if r.tx_bytes == 123456 && r.rx_bytes == 789012)
        );
    }

    #[test]
    fn test_parse_cgpaddr() {
        let result = parse_single_line("+CGPADDR: 1,\"10.202.165.254\",\"2409::1\"");
        assert!(
            matches!(result, Some(ParsedLine::Cgpaddr(ref r)) if r.cid == 1 && r.ipv4 == "10.202.165.254")
        );
    }

    #[test]
    fn test_parse_qeng_servingcell() {
        let line = "+QENG: \"servingcell\",\"NOCONN\",\"NR5G-SA\",\"TDD\",460,00,39074C001,751,72002F,504990,41,12,-64,-11,22,1,-";
        let result = parse_single_line(line);
        assert!(
            matches!(result, Some(ParsedLine::QengServingCell(ref r)) if r.rat == "NR5G-SA" && r.mcc == "460")
        );
    }

    #[test]
    fn test_parse_qcainfo_pcc() {
        let result = parse_single_line("+QCAINFO: \"PCC\",504990,12,\"NR5G BAND 41\",751");
        assert!(
            matches!(result, Some(ParsedLine::Qcainfo(ref r)) if r.component == "PCC" && r.earfcn == "504990")
        );
    }

    #[test]
    fn test_parse_qcainfo_scc() {
        let result = parse_single_line("+QCAINFO: \"SCC\",156490,3,\"NR5G BAND 28\",1,250,0,-,-");
        assert!(matches!(result, Some(ParsedLine::Qcainfo(ref r)) if r.component == "SCC"));
    }

    #[test]
    fn test_ok_error() {
        assert!(matches!(parse_single_line("OK"), Some(ParsedLine::Ok)));
        assert!(matches!(
            parse_single_line("ERROR"),
            Some(ParsedLine::Error)
        ));
        assert!(matches!(
            parse_single_line("+CME ERROR: 50"),
            Some(ParsedLine::Error)
        ));
    }

    #[test]
    fn test_parse_qtemp_temperature_cpuss() {
        let resp = "+QTEMP:\"modem-lte-sub6-pa1\",\"40\"\r\n+QTEMP:\"cpuss-0-usr\",\"42\"\r\n+QTEMP:\"mdmss-0-usr\",\"42\"";
        assert_eq!(parse_qtemp_temperature(resp), Some("42 °C".to_string()));
    }

    #[test]
    fn test_parse_qtemp_temperature_mdmss_first() {
        let resp = "+QTEMP:\"mdmss-0-usr\",\"41\"\r\n+QTEMP:\"cpuss-0-usr\",\"43\"";
        // find_map returns first match: mdmss
        assert_eq!(parse_qtemp_temperature(resp), Some("41 °C".to_string()));
    }

    #[test]
    fn test_parse_qtemp_temperature_no_match() {
        let resp = "+QTEMP:\"modem-lte-sub6-pa1\",\"40\"\r\n+QTEMP:\"modem-ambient-usr\",\"42\"";
        assert_eq!(parse_qtemp_temperature(resp), None);
    }

    #[test]
    fn test_parse_qtemp_temperature_empty() {
        assert_eq!(parse_qtemp_temperature(""), None);
    }

    #[test]
    fn test_parse_qtemp_temperature_invalid_value() {
        let resp = "+QTEMP:\"cpuss-0-usr\",\"--\"";
        assert_eq!(parse_qtemp_temperature(resp), None);
    }

    #[test]
    fn test_parse_qmbncfg_list() {
        let result = parse_single_line("+QMBNCFG: \"List\",0,1,\"RM520NGLAAR01A02M4G_01.004\"");
        assert!(
            matches!(result, Some(ParsedLine::Qmbncfg(ref r))
                if r.index == 0 && r.state == 1 && r.name == "RM520NGLAAR01A02M4G_01.004")
        );
    }

    #[test]
    fn test_parse_qmbncfg_ignores_non_list() {
        let result = parse_single_line("+QMBNCFG: \"AutoSel\",0");
        assert!(matches!(result, Some(ParsedLine::Other(_))));
    }

    #[test]
    fn test_parse_qmbncfg_ignores_empty_name() {
        let result = parse_single_line("+QMBNCFG: \"List\",0,0,\"\"");
        assert!(result.is_none());
    }

    #[test]
    fn test_parse_qmbncfg_malformed_numeric() {
        let result = parse_single_line("+QMBNCFG: \"List\",X,1,\"RM520NGLAAR01A02M4G_01.004\"");
        assert!(
            matches!(result, Some(ParsedLine::Qmbncfg(ref r))
                if r.index == 0 && r.state == 1 && r.name == "RM520NGLAAR01A02M4G_01.004")
        );
    }

    #[test]
    fn test_parse_qmbncfg_list_format_b() {
        // 部分固件（如 RM502Q-AE）返回 "List",<index>,"<name>",<state> 顺序
        let result = parse_single_line("+QMBNCFG: \"List\",4,\"VoLTE_OPNMKT_CT\",1");
        assert!(
            matches!(result, Some(ParsedLine::Qmbncfg(ref r))
                if r.index == 4 && r.state == 1 && r.name == "VoLTE_OPNMKT_CT")
        );
    }

    #[test]
    fn test_parse_qmbncfg_list_format_a_numeric_name() {
        // 格式 A 下 name 为纯数字时不应被误当成 state
        let result = parse_single_line("+QMBNCFG: \"List\",0,1,\"12345\"");
        assert!(
            matches!(result, Some(ParsedLine::Qmbncfg(ref r))
                if r.index == 0 && r.state == 1 && r.name == "12345")
        );
    }

    #[test]
    fn test_parse_qmbncfg_list_format_c_with_extra_fields() {
        // 实测 RM520N 固件：+QMBNCFG: "List",<index>,<state>,<status>,"<name>",<version>,<date>
        let result = parse_single_line("+QMBNCFG: \"List\",0,1,1,\"VoLTE_OPNMKT_CT\",0x0A0113E0,202204211");
        assert!(
            matches!(result, Some(ParsedLine::Qmbncfg(ref r))
                if r.index == 0 && r.state == 1 && r.name == "VoLTE_OPNMKT_CT")
        );
    }

    #[test]
    fn test_parse_qmbncfg_list_format_c_short() {
        // 格式 C 无版本/日期尾字段
        let result = parse_single_line("+QMBNCFG: \"List\",3,0,0,\"CZO2_Commercial\"");
        assert!(
            matches!(result, Some(ParsedLine::Qmbncfg(ref r))
                if r.index == 3 && r.state == 0 && r.name == "CZO2_Commercial")
        );
    }

    #[test]
    fn test_parse_qmbncfg_list_format_c_multiple_entries() {
        // 真实多条混合：非激活项 name 不应再被误读为 state
        let lines = "+QMBNCFG: \"List\",1,0,0,\"Volte_OpenMkt-Commercial-CMCC\",0x0A012010,202212151\n\
                     +QMBNCFG: \"List\",2,0,0,\"VoLTE-CU\",0x0A011561,202204211";
        let mut names = Vec::new();
        for line in lines.lines() {
            if let Some(ParsedLine::Qmbncfg(e)) = parse_single_line(line) {
                names.push(e.name);
            }
        }
        assert_eq!(names, vec!["Volte_OpenMkt-Commercial-CMCC", "VoLTE-CU"]);
    }

    // ── 以下测试基于真实设备 2026-07-01 采样数据 ──

    #[test]
    fn test_parse_cgpaddr_real_data() {
        // 真实设备输出：5 个 CID，CID 1 有有效 IPv4 + 点分 IPv6，CID 2 仅有点分 IPv6（放错位置），CID 3-5 全零
        let raw =
            "+CGPADDR: 1,\"10.172.99.214\",\"36.9.137.112.11.104.29.156.24.190.51.35.28.252.89.150\"\n\
             +CGPADDR: 2,\"36.9.129.112.11.10.92.211.24.190.51.33.74.23.82.57\"\n\
             +CGPADDR: 3,\"0.0.0.0\",\"0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0\"\n\
             +CGPADDR: 4,\"0.0.0.0\",\"0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0\"\n\
             +CGPADDR: 5,\"0.0.0.0\",\"0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0\"";
        let mut telemetry = crate::actor::telemetry::TelemetryData::default();
        parse_cgpaddr(raw, &mut telemetry);
        assert_eq!(telemetry.ipv4, Some("10.172.99.214".to_string()));
        assert_eq!(telemetry.ipv6, Some("2409:8970:b68:1d9c:18be:3323:1cfc:5996".to_string()));
    }

    #[test]
    fn test_parse_cgpaddr_all_zero() {
        // 所有 CID 均为 0.0.0.0，应回退为 "--"
        let raw = "+CGPADDR: 1,\"0.0.0.0\",\"0.0.0.0\"\n+CGPADDR: 2,\"0.0.0.0\"";
        let mut telemetry = crate::actor::telemetry::TelemetryData::default();
        parse_cgpaddr(raw, &mut telemetry);
        assert!(telemetry.ipv4.is_none());
        assert!(telemetry.ipv6.is_none());
    }

    #[test]
    fn test_parse_qeng_real_nr5g_sa() {
        // 真实 NR5G-SA 服务小区数据：NOCONN, TDD, 46000, cell=39074C001
        let raw = "+QENG: \"servingcell\",\"NOCONN\",\"NR5G-SA\",\"TDD\",460,00,39074C001,751,72002F,504990,41,12,-65,-11,19,1,-";
        let mut telemetry = crate::actor::telemetry::TelemetryData::default();
        parse_qeng(raw, &mut telemetry);

        assert_eq!(telemetry.network_mode, Some("NR5G-SA TDD".to_string()));
        assert_eq!(telemetry.mccmnc, Some("46000".to_string()));
        assert_eq!(telemetry.cell_id, Some("39074C001".to_string()));
        assert_eq!(telemetry.enb_id, Some("39074C".to_string()));
        assert_eq!(telemetry.tac, Some("72002F".to_string()));
        assert_eq!(telemetry.bands, Some("NR5G BAND 41".to_string()));
        assert_eq!(telemetry.bandwidth, Some("NR 100 MHz".to_string()));
        assert_eq!(telemetry.earfcn, Some("504990".to_string()));
        assert_eq!(telemetry.pci, Some("751".to_string()));

        // 信号百分比计算：rsrp=-65 → (-65+140)/96*100 = 78
        assert_eq!(telemetry.signal_percentage, Some("78%".to_string()));
        assert_eq!(telemetry.ss_rsrp, Some("-65 / 78%".to_string()));
        // rsrq=-11 → (-11+20)/17*100 = 52
        assert_eq!(telemetry.ss_rsrq, Some("-11 / 52%".to_string()));
        // sinr=19 → (19+20)/50*100 = 78
        assert_eq!(telemetry.sinr, Some("19 / 78%".to_string()));

        // assessment: rsrp=-65 > -80 (true), sinr=19 > 20 (false) → "Good"
        assert_eq!(telemetry.assessment, Some("Good".to_string()));
    }

    #[test]
    fn test_parse_qeng_non_ascii_cell_id_no_panic() {
        // 固件异常输出非 ASCII 乱码 cell_id（"abéé" 含 2 字节 UTF-8 字符），
        // 旧代码 `cell_id[..len-3]` 切片边界 len-3=3 会落在 é(字节 2-3) 中间导致 panic。
        let raw = "+QENG: \"servingcell\",\"NOCONN\",\"NR5G-SA\",\"TDD\",460,00,abéé,751,72002F,504990,41,12,-65,-11,19,1,-";
        let mut telemetry = crate::actor::telemetry::TelemetryData::default();
        parse_qeng(raw, &mut telemetry);
        // 不应 panic，非 ASCII 时 enb_id 回退为完整 cell_id
        assert_eq!(telemetry.cell_id, Some("abéé".to_string()));
        assert_eq!(telemetry.enb_id, Some("abéé".to_string()));
    }

    #[test]
    fn test_parse_qcainfo_real_pcc_scc() {
        // 真实 CA 数据：PCC(NR5G BAND 41, 12=100MHz) + SCC(NR5G BAND 28, 3=20MHz)
        let raw =
            "+QCAINFO: \"PCC\",504990,12,\"NR5G BAND 41\",751\n\
             +QCAINFO: \"SCC\",156490,3,\"NR5G BAND 28\",1,250,0,-,-";
        let mut telemetry = crate::actor::telemetry::TelemetryData::default();
        parse_qcainfo(raw, &mut telemetry);

        assert_eq!(telemetry.bands, Some("NR5G BAND 41, NR5G BAND 28".to_string()));
        assert_eq!(telemetry.bandwidth, Some("NR 120 MHz (100+20)".to_string()));
        assert_eq!(telemetry.earfcn, Some("504990, 156490".to_string()));
        // SCC pci 通过 grammar 修复正确解析为 250
        assert_eq!(telemetry.pci, Some("751, 250".to_string()));
    }

    #[test]
    fn test_parse_qcainfo_single_carrier() {
        // 单载波场景：QCAINFO 仅返回一行 PCC，频宽不应有冗余括号
        let raw = "+QCAINFO: \"PCC\",504990,12,\"NR5G BAND 41\",751";
        let mut telemetry = crate::actor::telemetry::TelemetryData::default();
        parse_qcainfo(raw, &mut telemetry);

        assert_eq!(telemetry.bands, Some("NR5G BAND 41".to_string()));
        assert_eq!(telemetry.bandwidth, Some("NR 100 MHz".to_string()));
        assert_eq!(telemetry.earfcn, Some("504990".to_string()));
        assert_eq!(telemetry.pci, Some("751".to_string()));
    }

    #[test]
    fn test_parse_qcainfo_empty() {
        let mut telemetry = crate::actor::telemetry::TelemetryData::default();
        parse_qcainfo("", &mut telemetry);
        // 空响应不应改动 telemetry
        assert!(telemetry.bands.is_none());
        assert!(telemetry.bandwidth.is_none());
    }

    #[test]
    fn test_parse_qtemp_temperature_real_full() {
        // 真实完整 QTEMP 传感器输出，cpuss-0-usr 最先匹配
        let resp =
            "+QTEMP:\"modem-lte-sub6-pa1\",\"40\"\n\
             +QTEMP:\"modem-sdr0-pa0\",\"0\"\n\
             +QTEMP:\"modem-sdr0-pa1\",\"0\"\n\
             +QTEMP:\"modem-sdr0-pa2\",\"0\"\n\
             +QTEMP:\"modem-sdr1-pa0\",\"0\"\n\
             +QTEMP:\"modem-sdr1-pa1\",\"0\"\n\
             +QTEMP:\"modem-sdr1-pa2\",\"0\"\n\
             +QTEMP:\"modem-mmw0\",\"0\"\n\
             +QTEMP:\"aoss-0-usr\",\"42\"\n\
             +QTEMP:\"cpuss-0-usr\",\"42\"\n\
             +QTEMP:\"mdmq6-0-usr\",\"42\"\n\
             +QTEMP:\"mdmss-0-usr\",\"42\"\n\
             +QTEMP:\"mdmss-1-usr\",\"42\"\n\
             +QTEMP:\"mdmss-2-usr\",\"42\"\n\
             +QTEMP:\"mdmss-3-usr\",\"41\"\n\
             +QTEMP:\"modem-lte-sub6-pa2\",\"40\"\n\
             +QTEMP:\"modem-ambient-usr\",\"41\"";
        assert_eq!(parse_qtemp_temperature(resp), Some("42 °C".to_string()));
    }

    #[test]
    fn test_parse_qtemp_temperature_mdmss_before_cpuss() {
        // mdmss 传感器出现在 cpuss 之前，应优先返回 mdmss
        let resp =
            "+QTEMP:\"mdmss-0-usr\",\"41\"\n\
             +QTEMP:\"cpuss-0-usr\",\"42\"";
        assert_eq!(parse_qtemp_temperature(resp), Some("41 °C".to_string()));
    }

    #[test]
    fn test_end_to_end_real_device_polling_cycle() {
        // 模拟真实轮询循环：按顺序调用 CGPADDR → QENG → QCAINFO → QTEMP 解析
        let cgpaddr_raw =
            "+CGPADDR: 1,\"10.172.99.214\",\"36.9.137.112.11.104.29.156.24.190.51.35.28.252.89.150\"\n\
             +CGPADDR: 2,\"36.9.129.112.11.10.92.211.24.190.51.33.74.23.82.57\"\n\
             +CGPADDR: 3,\"0.0.0.0\",\"0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0\"\n\
             +CGPADDR: 4,\"0.0.0.0\",\"0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0\"\n\
             +CGPADDR: 5,\"0.0.0.0\",\"0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0\"";
        let qeng_raw = "+QENG: \"servingcell\",\"NOCONN\",\"NR5G-SA\",\"TDD\",460,00,39074C001,751,72002F,504990,41,12,-65,-11,19,1,-";
        let qcainfo_raw =
            "+QCAINFO: \"PCC\",504990,12,\"NR5G BAND 41\",751\n\
             +QCAINFO: \"SCC\",156490,3,\"NR5G BAND 28\",1,250,0,-,-";
        let qtemp_raw =
            "+QTEMP:\"modem-lte-sub6-pa1\",\"40\"\n\
             +QTEMP:\"modem-sdr0-pa0\",\"0\"\n\
             +QTEMP:\"modem-sdr0-pa1\",\"0\"\n\
             +QTEMP:\"modem-sdr0-pa2\",\"0\"\n\
             +QTEMP:\"modem-sdr1-pa0\",\"0\"\n\
             +QTEMP:\"modem-sdr1-pa1\",\"0\"\n\
             +QTEMP:\"modem-sdr1-pa2\",\"0\"\n\
             +QTEMP:\"modem-mmw0\",\"0\"\n\
             +QTEMP:\"aoss-0-usr\",\"42\"\n\
             +QTEMP:\"cpuss-0-usr\",\"42\"\n\
             +QTEMP:\"mdmq6-0-usr\",\"42\"\n\
             +QTEMP:\"mdmss-0-usr\",\"42\"\n\
             +QTEMP:\"mdmss-1-usr\",\"42\"\n\
             +QTEMP:\"mdmss-2-usr\",\"42\"\n\
             +QTEMP:\"mdmss-3-usr\",\"41\"\n\
             +QTEMP:\"modem-lte-sub6-pa2\",\"40\"\n\
             +QTEMP:\"modem-ambient-usr\",\"41\"";

        let mut telemetry = crate::actor::telemetry::TelemetryData::default();

        // 第 1 步：CGPADDR → ipv4 / ipv6
        parse_cgpaddr(cgpaddr_raw, &mut telemetry);
        assert_eq!(telemetry.ipv4, Some("10.172.99.214".to_string()));
        assert_eq!(telemetry.ipv6, Some("2409:8970:b68:1d9c:18be:3323:1cfc:5996".to_string()));

        // 第 2 步：QENG → 网络模式 / 小区 / 信号
        parse_qeng(qeng_raw, &mut telemetry);
        assert_eq!(telemetry.network_mode, Some("NR5G-SA TDD".to_string()));
        assert_eq!(telemetry.mccmnc, Some("46000".to_string()));
        assert_eq!(telemetry.cell_id, Some("39074C001".to_string()));
        assert_eq!(telemetry.enb_id, Some("39074C".to_string()));
        assert_eq!(telemetry.tac, Some("72002F".to_string()));
        assert_eq!(telemetry.signal_percentage, Some("78%".to_string()));
        assert_eq!(telemetry.ss_rsrp, Some("-65 / 78%".to_string()));
        assert_eq!(telemetry.ss_rsrq, Some("-11 / 52%".to_string()));
        assert_eq!(telemetry.sinr, Some("19 / 78%".to_string()));
        assert_eq!(telemetry.assessment, Some("Good".to_string()));
        // QENG 设置了 bands/bandwidth/earfcn/pci，后续会被 QCAINFO 覆盖
        assert_eq!(telemetry.bands, Some("NR5G BAND 41".to_string()));
        assert_eq!(telemetry.bandwidth, Some("NR 100 MHz".to_string()));
        assert_eq!(telemetry.earfcn, Some("504990".to_string()));
        assert_eq!(telemetry.pci, Some("751".to_string()));

        // 第 3 步：QCAINFO → 覆盖 bands/bandwidth/earfcn/pci（载波聚合）
        parse_qcainfo(qcainfo_raw, &mut telemetry);
        assert_eq!(telemetry.bands, Some("NR5G BAND 41, NR5G BAND 28".to_string()));
        assert_eq!(telemetry.bandwidth, Some("NR 120 MHz (100+20)".to_string()));
        assert_eq!(telemetry.earfcn, Some("504990, 156490".to_string()));
        assert_eq!(telemetry.pci, Some("751, 250".to_string())); // SCC pci 正确解析为 250

        // 第 4 步：QTEMP → 温度
        assert_eq!(parse_qtemp_temperature(qtemp_raw), Some("42 °C".to_string()));
        telemetry.temperature = parse_qtemp_temperature(qtemp_raw);
        assert_eq!(telemetry.temperature, Some("42 °C".to_string()));

        // 验证 QENG 设置的字段不被后续解析破坏
        assert_eq!(telemetry.network_mode, Some("NR5G-SA TDD".to_string()));
        assert_eq!(telemetry.mccmnc, Some("46000".to_string()));
        assert_eq!(telemetry.cell_id, Some("39074C001".to_string()));
        assert_eq!(telemetry.signal_percentage, Some("78%".to_string()));
        assert_eq!(telemetry.assessment, Some("Good".to_string()));
    }

    #[test]
    fn test_parse_qeng_carrier_aggregation_multiple_servingcell() {
        // 多载波聚合场景：两个 +QENG servingcell 行
        let raw =
            "+QENG: \"servingcell\",\"CONNECT\",\"NR5G-SA\",\"TDD\",460,00,39074C001,751,72002F,504990,41,12,-65,-11,19,1,-\n\
             +QENG: \"servingcell\",\"CONNECT\",\"NR5G-SA\",\"TDD\",460,00,39074C001,250,72002F,156490,28,3,-70,-12,15,1,-";
        let mut telemetry = crate::actor::telemetry::TelemetryData::default();
        parse_qeng(raw, &mut telemetry);

        assert_eq!(telemetry.bands, Some("NR5G BAND 41, NR5G BAND 28".to_string()));
        assert_eq!(telemetry.bandwidth, Some("NR 120 MHz (100+20)".to_string()));
        assert_eq!(telemetry.earfcn, Some("504990, 156490".to_string()));
        assert_eq!(telemetry.pci, Some("751, 250".to_string()));
        // 使用 PCC（首行）的信号值
        assert_eq!(telemetry.signal_percentage, Some("78%".to_string()));
    }

    #[test]
    fn test_parse_qeng_neighbour_lte_and_nr() {
        // 混合 LTE + NR5G 邻区真实场景
        let raw =
            "+QENG: \"neighbourcell\",\"LTE\",460,01,123,6300,-95,-8,-9,27\n\
             +QENG: \"neighbourcell\",\"LTE\",460,01,124,6299,-102,-10,-11,25\n\
             +QENG: \"neighbourcell\",\"NR5G\",460,01,456,500000,-90,-6,-7,28\n\
             OK\r\n";
        let cells = parse_qeng_neighbour(raw);
        assert_eq!(cells.len(), 3);

        // LTE 邻区 1
        assert_eq!(cells[0].rat, "LTE");
        assert_eq!(cells[0].mcc, "460");
        assert_eq!(cells[0].mnc, "01");
        assert_eq!(cells[0].pci, "123");
        assert_eq!(cells[0].earfcn, "6300");
        assert_eq!(cells[0].rsrp, "-95");
        assert_eq!(cells[0].rsrq, "-8");
        assert_eq!(cells[0].sinr, "-9");
        assert_eq!(cells[0].srxlev, "27");

        // NR5G 邻区
        assert_eq!(cells[2].rat, "NR5G");
        assert_eq!(cells[2].pci, "456");
        assert_eq!(cells[2].earfcn, "500000");
        assert_eq!(cells[2].rsrp, "-90");
    }

    #[test]
    fn test_parse_qeng_neighbour_empty() {
        let cells = parse_qeng_neighbour("");
        assert!(cells.is_empty());
    }

    #[test]
    fn test_parse_qeng_neighbour_no_match() {
        // servingcell 行不应被误解析为 neighbourcell
        let raw = "+QENG: \"servingcell\",\"NOCONN\",\"NR5G-SA\",\"TDD\",460,00,39074C001,751,72002F,504990,41,12,-65,-11,19,1,-";
        let cells = parse_qeng_neighbour(raw);
        assert!(cells.is_empty());
    }

    #[test]
    fn test_parse_qeng_lte_servingcell() {
        // 移远 LTE servingcell 标准布局（含 TAC，频宽分 UL/DL 两段）
        // "servingcell",state,LTE,FDD,mcc,mnc,cellid,pci,earfcn,band,ul_bw,dl_bw,tac,rsrp,rsrq,rssi,sinr
        let raw = "+QENG: \"servingcell\",\"CONNECT\",\"LTE\",\"FDD\",460,00,39074C001,751,6300,3,20,20,DE10,-65,-11,-70,19";
        let mut telemetry = crate::actor::telemetry::TelemetryData::default();
        parse_qeng(raw, &mut telemetry);

        assert_eq!(telemetry.network_mode, Some("LTE FDD".to_string()));
        assert_eq!(telemetry.bands, Some("LTE BAND 3".to_string()));
        // 无 NR 前缀
        assert_eq!(telemetry.bandwidth, Some("20 MHz".to_string()));
        assert_eq!(telemetry.earfcn, Some("6300".to_string()));
        assert_eq!(telemetry.pci, Some("751".to_string()));
        // 下标 12 为 TAC
        assert_eq!(telemetry.tac, Some("DE10".to_string()));
        // 下表 13/14/15/16 分别为 RSRP/RSRQ/RSSI/SINR
        assert_eq!(telemetry.ss_rsrp, Some("-65 / 78%".to_string()));
        assert_eq!(telemetry.ss_rsrq, Some("-11 / 52%".to_string()));
        assert_eq!(telemetry.sinr, Some("19 / 78%".to_string()));
        // 不得把十六进制 TAC 当作 RSRP 导致信号跌为 0%
        assert_eq!(telemetry.signal_percentage, Some("78%".to_string()));
    }

    #[test]
    fn test_parse_qeng_lte_enb_id_is_20bit() {
        // LTE ECI 为 28-bit / 7 位 Hex，前 5 位是 eNB ID（此处 5F1EA）。
        // 旧实现统一砍掉末尾 3 位会得到 "5F1E"，基站编号整体算错。
        let raw = "+QENG: \"servingcell\",\"CONNECT\",\"LTE\",\"FDD\",460,01,5F1EA15,12,1650,3,20,20,DE10,-65,-11,-70,19";
        let mut telemetry = crate::actor::telemetry::TelemetryData::default();
        parse_qeng(raw, &mut telemetry);

        assert_eq!(telemetry.cell_id, Some("5F1EA15".to_string()));
        assert_eq!(telemetry.enb_id, Some("5F1EA".to_string()));
    }

    #[test]
    fn test_parse_qeng_nsa_en_dc_three_lines() {
        // 真实 EN-DC 输出：状态行 + LTE 锚点行 + NR5G-NSA 从载波行。
        // 旧实现只认首字段为 "servingcell" 的行，后两行全部被丢弃，
        // NSA 下界面所有信号/频段/小区指标都会变成 --。
        let raw = "+QENG: \"servingcell\",\"NOCONN\"\n\
                   +QENG: \"LTE\",\"FDD\",460,01,5F1EA15,12,1650,3,20,20,DE10,-99,-12,-67,11,9\n\
                   +QENG: \"NR5G-NSA\",460,01,747,-71,13,-11,627264,78,12,1";
        let mut telemetry = crate::actor::telemetry::TelemetryData::default();
        parse_qeng(raw, &mut telemetry);

        // 主小区仍是 LTE 锚点，但组网形态必须标注为 NSA
        assert_eq!(telemetry.network_mode, Some("NR5G-NSA (LTE 锚点)".to_string()));
        assert_eq!(telemetry.mccmnc, Some("46001".to_string()));
        assert_eq!(telemetry.cell_id, Some("5F1EA15".to_string()));
        assert_eq!(telemetry.enb_id, Some("5F1EA".to_string()));
        assert_eq!(telemetry.tac, Some("DE10".to_string()));

        // 信号取 LTE 锚点：rsrp=-99 → 42%，rsrq=-12 → 47%，sinr=11 → 62%
        assert_eq!(telemetry.signal_percentage, Some("42%".to_string()));
        assert_eq!(telemetry.ss_rsrp, Some("-99 / 42%".to_string()));
        assert_eq!(telemetry.ss_rsrq, Some("-12 / 47%".to_string()));
        assert_eq!(telemetry.sinr, Some("11 / 62%".to_string()));

        // 锚点与从载波都进聚合列表：LTE B3 20MHz + NR n78 100MHz
        assert_eq!(telemetry.bands, Some("LTE BAND 3, NR5G BAND 78".to_string()));
        assert_eq!(telemetry.bandwidth, Some("120 MHz (20+100)".to_string()));
        assert_eq!(telemetry.earfcn, Some("1650, 627264".to_string()));
        assert_eq!(telemetry.pci, Some("12, 747".to_string()));
    }

    #[test]
    fn test_parse_qeng_state_only_line_leaves_telemetry_untouched() {
        // 脱网时模组只回状态行，不含 RAT/小区数据，不得用它覆盖出空值字段
        let raw = "+QENG: \"servingcell\",\"SEARCH\"";
        let mut telemetry = crate::actor::telemetry::TelemetryData::default();
        parse_qeng(raw, &mut telemetry);

        assert!(telemetry.network_mode.is_none());
        assert!(telemetry.cell_id.is_none());
        assert!(telemetry.enb_id.is_none());
        assert!(telemetry.signal_percentage.is_none());
        assert!(telemetry.bands.is_none());
    }

    #[test]
    fn test_parse_cops_scan_act_mapping() {
        // 真实扫频：LTE 基站 AcT=7，NR5G 基站 AcT=11/12/13，2G/3G 为 0/2
        let raw = "+COPS: (2,\"CHN-UNICOM\",\"UNICOM\",\"46001\",7),\
                   (1,\"CHN-MOBILE\",\"CMCC\",\"46000\",7),\
                   (1,\"CHN-UNICOM\",\"UNICOM\",\"46001\",11),\
                   (3,\"CHN-MOBILE\",\"CMCC\",\"46000\",12),\
                   (1,\"CMCC\",\"CMCC\",\"46000\",2),\
                   (3,\"CMCC\",\"CMCC\",\"46000\",0)";
        let nets = parse_cops_scan(raw);
        assert_eq!(nets.len(), 6);
        assert_eq!(nets[0]["technology"], "LTE");
        assert_eq!(nets[1]["technology"], "LTE");
        assert_eq!(nets[2]["technology"], "NR5G");
        assert_eq!(nets[3]["technology"], "NR5G");
        assert_eq!(nets[4]["technology"], "WCDMA");
        assert_eq!(nets[5]["technology"], "GSM");
    }

    #[test]
    fn test_parse_qcainfo_lte_band_label() {
        // LTE 下 QCAINFO 的 band 字段为裸数字，不应被拼成 "NR5G BAND 3"
        let raw = "+QCAINFO: \"PCC\",6300,100,\"3\",751";
        let mut telemetry = crate::actor::telemetry::TelemetryData::default();
        parse_qcainfo(raw, &mut telemetry);

        assert_eq!(telemetry.bands, Some("LTE BAND 3".to_string()));
        assert_eq!(telemetry.bandwidth, Some("20 MHz".to_string()));
        assert_eq!(telemetry.earfcn, Some("6300".to_string()));
    }

    #[test]
    fn test_parse_qcainfo_lte_prefixed_band_not_doubled() {
        // 部分固件已带 "LTE BAND " 前缀，不可再叠加
        let raw = "+QCAINFO: \"PCC\",6300,100,\"LTE BAND 3\",751";
        let mut telemetry = crate::actor::telemetry::TelemetryData::default();
        parse_qcainfo(raw, &mut telemetry);

        assert_eq!(telemetry.bands, Some("LTE BAND 3".to_string()));
    }

    // ── RM502Q-AE (高通 SDX55) 实测响应兼容测试 ──

    #[test]
    fn test_parse_qtemp_rm502q_sdx55_sensors() {
        // RM502Q-AE / RM500Q (SDX55) 传感器名不含 cpuss/mdmss，使用 cpu0-a7-usr / mdm-core-usr 等
        let resp = "+QTEMP:\"qfe_wtr_pa0\",\"36\"\r\n\
                    +QTEMP:\"aoss0-usr\",\"39\"\r\n\
                    +QTEMP:\"cpu0-a7-usr\",\"43\"\r\n\
                    +QTEMP:\"mdm-5g-usr\",\"44\"\r\n\
                    +QTEMP:\"mdm-core-usr\",\"44\"\r\n\
                    +QTEMP:\"sdx-case-therm-usr\",\"41\"\r\n";
        assert_eq!(parse_qtemp_temperature(resp), Some("43 °C".to_string()));
    }

    #[test]
    fn test_parse_qtemp_rm502q_mdm_core_only() {
        let resp = "+QTEMP:\"qfe_wtr_pa0\",\"36\"\r\n+QTEMP:\"mdm-core-usr\",\"48\"\r\n";
        assert_eq!(parse_qtemp_temperature(resp), Some("48 °C".to_string()));
    }

    #[test]
    fn test_parse_qeng_rm502q_lte_index_bandwidth() {
        // RM502Q-AE 实测 LTE servingcell：ul_bw=5, dl_bw=5（索引 5 表示 20 MHz，而非 5 MHz）
        let raw = "+QENG: \"servingcell\",\"NOCONN\",\"LTE\",\"FDD\",510,10,207EE21,320,500,1,5,5,4DA,-105,-13,-72,12,0,-,22";
        let mut telemetry = crate::actor::telemetry::TelemetryData::default();
        parse_qeng(raw, &mut telemetry);

        assert_eq!(telemetry.network_mode, Some("LTE FDD".to_string()));
        assert_eq!(telemetry.bands, Some("LTE BAND 1".to_string()));
        assert_eq!(telemetry.bandwidth, Some("20 MHz".to_string()));
        assert_eq!(telemetry.pci, Some("320".to_string()));
        assert_eq!(telemetry.tac, Some("4DA".to_string()));
    }

    #[test]
    fn test_parse_qeng_rm502q_inactive_nsa_sentinel_ignored() {
        // RM502Q-AE / RM500Q 在空闲 EN-DC 下常返回 pci=65535, rsrp=-32768 的 NR5G-NSA 占位行，
        // 不应被误判为已激活 NSA 载波，也不应拼出 "NR5G BAND " 或 65535 PCI。
        let raw = "+QENG: \"servingcell\",\"NOCONN\"\n\
                   +QENG: \"LTE\",\"FDD\",240,02,5F1EA15,12,1650,3,3,3,DE10,-99,-12,-67,11,9\n\
                   +QENG: \"NR5G-NSA\",240,02,65535,-32768,-32768,-32768";
        let mut telemetry = crate::actor::telemetry::TelemetryData::default();
        parse_qeng(raw, &mut telemetry);

        assert_eq!(telemetry.network_mode, Some("LTE FDD".to_string()));
        assert_eq!(telemetry.bands, Some("LTE BAND 3".to_string()));
        assert_eq!(telemetry.bandwidth, Some("10 MHz".to_string()));
        assert_eq!(telemetry.pci, Some("12".to_string()));
        assert_eq!(telemetry.earfcn, Some("1650".to_string()));
    }

    #[test]
    fn test_parse_qeng_wcdma_servingcell() {
        let raw = "+QENG: \"servingcell\",\"NOCONN\",\"WCDMA\",460,01,4521,123456,10713,123,0,-85,-7,0,0,0,0,0";
        let mut telemetry = crate::actor::telemetry::TelemetryData::default();
        parse_qeng(raw, &mut telemetry);

        assert_eq!(telemetry.network_mode, Some("WCDMA".to_string()));
        assert_eq!(telemetry.mccmnc, Some("46001".to_string()));
        assert_eq!(telemetry.cell_id, Some("123456".to_string()));
        assert_eq!(telemetry.tac, Some("4521".to_string()));
        assert_eq!(telemetry.earfcn, Some("10713".to_string()));
        assert_eq!(telemetry.pci, Some("123".to_string()));
    }

    #[test]
    fn test_parse_qcainfo_rm502q_lte_pcc_and_lowercase_scc() {
        // RM502Q-AE 实测 QCAINFO：10 字段 LTE PCC（index 4 是 state=1，index 5 是 PCI=414）
        // 以及小写 "scc" 行（index 4 是 state=2，index 5 是 PCI=41）
        let raw = "+QCAINFO: \"PCC\",1850,100,\"LTE BAND 3\",1,414,-76,-10,-43,9\n\
                   +QCAINFO: \"scc\",2435,25,\"LTE BAND 5\",2,41,-88,-16,-55,-2";
        let mut telemetry = crate::actor::telemetry::TelemetryData::default();
        parse_qcainfo(raw, &mut telemetry);

        assert_eq!(telemetry.bands, Some("LTE BAND 3, LTE BAND 5".to_string()));
        assert_eq!(telemetry.bandwidth, Some("25 MHz (20+5)".to_string()));
        assert_eq!(telemetry.earfcn, Some("1850, 2435".to_string()));
        assert_eq!(telemetry.pci, Some("414, 41".to_string()));
    }

    #[test]
    fn test_parse_qeng_neighbour_intra_inter() {
        let raw = "+QENG: \"neighbourcell intra\",\"LTE\",38950,276,-3,-88,-65,0,37,7,16,6,44\n\
                   +QENG: \"neighbourcell inter\",\"LTE\",1650,102,-11,-96,-72,5,25\n\
                   OK\r\n";
        let cells = parse_qeng_neighbour(raw);
        assert_eq!(cells.len(), 2);
        assert_eq!(cells[0].rat, "LTE");
        assert_eq!(cells[0].earfcn, "38950");
        assert_eq!(cells[0].pci, "276");
        assert_eq!(cells[0].rsrq, "-3");
        assert_eq!(cells[0].rsrp, "-88");
        assert_eq!(cells[1].earfcn, "1650");
        assert_eq!(cells[1].pci, "102");
    }

    #[test]
    fn test_parse_cgpaddr_ipv6_only_in_first_slot() {
        let raw = "+CGPADDR: 1,\"36.9.129.112.11.10.92.211.24.190.51.33.74.23.82.57\"";
        let mut telemetry = crate::actor::telemetry::TelemetryData::default();
        parse_cgpaddr(raw, &mut telemetry);
        assert!(telemetry.ipv4.is_none());
        assert_eq!(
            telemetry.ipv6,
            Some("2409:8170:b0a:5cd3:18be:3321:4a17:5239".to_string())
        );
    }
