//! 移远模组真机驱动（经 `atcmd_rs` 子进程独占串口）。

use std::time::Duration;

use crate::actor::action::DiagnosticType;
use crate::actor::telemetry::TelemetryData;
use crate::at::{
    builder::{encode_ucs2_hex, sanitize_at_param, sanitize_sms_body, sms_hex_body_if_needed},
    format_bytes,
    parser::{
        ParsedLine, is_valid_data_apn, parse_cgpaddr, parse_cops_scan, parse_net_status,
        parse_qcainfo, parse_qeng, parse_qtemp_temperature, parse_signal_quality, parse_single_line,
    },
};
use crate::backend::process::{
    extract_first_data_line, fetch_network_provider, parse_qcfg_usbnet, query_device_bands,
    send_at_command_inner, send_at_command_inner_with_timeout, send_at_get_line,
    send_sms_command_inner,
};
use crate::backend::{DeviceInfoData, HardwareBackend};
use crate::device::{self, DeviceId, DeviceProfile};
use crate::logger::push_log;

pub struct RealBackend {
    pub serial_path: String,
    pub profile: &'static DeviceProfile,
}

impl RealBackend {
    pub async fn new(serial_path: String) -> Self {
        let mut backend = Self {
            serial_path,
            profile: &device::PROFILE_GENERIC,
        };
        // 必须使用 std::path 再次检查，因为 main() 中构造前可能路径已不存在
        if std::path::Path::new(&backend.serial_path).exists() {
            // 直接用完整 AT+CGMM 响应匹配，避免串口残留启动 URC（RDY / +QIND）抢占首行导致误降级
            if let Ok(raw_cgmm) = send_at_command_inner(&backend.serial_path, "AT+CGMM").await {
                let detected = device::lookup_profile(&raw_cgmm);
                let label = extract_first_data_line(&raw_cgmm)
                    .unwrap_or_else(|| raw_cgmm.trim().to_string());
                if detected.id != DeviceId::Generic {
                    push_log(
                        "INFO",
                        "Device",
                        &format!("检测到模组: {} → Profile: {}", label, detected.name),
                    );
                    backend.profile = detected;
                    return backend;
                }
                push_log(
                    "WARN",
                    "Device",
                    &format!("AT+CGMM ({}) 未命中已知模组，尝试通过 AT+CGMR 回退识别...", label),
                );
            } else {
                push_log("WARN", "Device", "AT+CGMM 无响应，尝试通过 AT+CGMR 回退识别...");
            }

            // 回退到 AT+CGMR（如 RM502QAEAAR11A04M4G 同样含模组型号前缀）
            if let Ok(raw_cgmr) = send_at_command_inner(&backend.serial_path, "AT+CGMR").await {
                let detected = device::lookup_profile(&raw_cgmr);
                let label = extract_first_data_line(&raw_cgmr)
                    .unwrap_or_else(|| raw_cgmr.trim().to_string());
                push_log(
                    "INFO",
                    "Device",
                    &format!("AT+CGMR 识别: {} → Profile: {}", label, detected.name),
                );
                backend.profile = detected;
            } else {
                push_log("WARN", "Device", "AT+CGMR 无响应，使用通用 Quectel Profile");
            }
        } else {
            push_log("WARN", "Device", "串口设备不存在，使用通用 Quectel Profile");
        }
        backend
    }
}

#[async_trait::async_trait]
impl HardwareBackend for RealBackend {
    async fn exec_raw_at(&self, cmd: &str) -> String {
        match send_at_command_inner(&self.serial_path, cmd).await {
            Ok(resp) => resp,
            Err(e) => format!("ERROR: {}", e),
        }
    }

    async fn read_sms_list(&self) -> String {
        let _ = send_at_command_inner(&self.serial_path, "AT+CMGF=1").await;
        let _ = send_at_command_inner(&self.serial_path, "AT+CSCS=\"GSM\"").await;
        // 短信条数多时模组逐条吐出 +CMGL 记录，默认 10s 超时会中途截断正文
        send_at_command_inner_with_timeout(
            &self.serial_path,
            "AT+CMGL=\"ALL\"",
            Duration::from_secs(45),
        )
        .await
        .unwrap_or_else(|_| "+CMGL: 0 messages\r\nOK\r\n".to_string())
    }

    async fn configure_apn(
        &self,
        apn: &str,
        user: &str,
        pass: &str,
        auth_type: u8,
    ) -> Result<String, String> {
        let apn = sanitize_at_param(apn);
        let user = sanitize_at_param(user);
        let pass = sanitize_at_param(pass);
        send_at_command_inner(
            &self.serial_path,
            &format!("AT+CGDCONT=1,\"IPV4V6\",\"{}\"", apn),
        )
        .await?;
        if !user.is_empty() {
            send_at_command_inner(
                &self.serial_path,
                &format!("AT+CGAUTH=1,{},\"{}\",\"{}\"", auth_type, user, pass),
            )
            .await?;
        } else {
            // 用户清空账号密码时必须显式关闭鉴权：仅跳过 AT+CGAUTH 会保留模组里
            // 上一次写入的 username/password，导致「清空后仍鉴权失败」
            let _ = send_at_command_inner(&self.serial_path, "AT+CGAUTH=1,0").await;
        }
        Ok(format!("APN {} 设置已应用", apn))
    }

    async fn set_network_mode_pref(&self, mode: &str) -> Result<String, String> {
        let at_mode = match mode {
            "nr5g" => "AT+QNWPREFCFG=\"mode_pref\",NR5G",
            "lte" => "AT+QNWPREFCFG=\"mode_pref\",LTE",
            "nr5g_lte" => "AT+QNWPREFCFG=\"mode_pref\",LTE:NR5G",
            "wcdma" => "AT+QNWPREFCFG=\"mode_pref\",WCDMA",
            "auto" => "AT+QNWPREFCFG=\"mode_pref\",AUTO",
            "disable_sa" => "AT+QNWPREFCFG=\"nr5g_disable_mode\",1",
            "disable_nsa" => "AT+QNWPREFCFG=\"nr5g_disable_mode\",2",
            "enable_all_5g" => "AT+QNWPREFCFG=\"nr5g_disable_mode\",0",
            _ => return Err(format!("不支持的网络模式参数: {}", mode)),
        };
        send_at_command_inner(&self.serial_path, at_mode).await
    }

    async fn set_data_session(&self, connect: bool) -> Result<String, String> {
        let action_val = if connect { "1" } else { "0" };
        send_at_command_inner(&self.serial_path, &format!("AT+CGACT={},1", action_val)).await?;
        Ok(if connect {
            "拨号连接指令已下发"
        } else {
            "拨号断开指令已下发"
        }
        .to_string())
    }

    async fn scan_available_networks(&self) -> Vec<serde_json::Value> {
        push_log("INFO", "Scan", "开始网络扫描 (AT+COPS=?, 240s 超时)...");
        match send_at_command_inner_with_timeout(
            &self.serial_path,
            "AT+COPS=?",
            Duration::from_secs(240),
        )
        .await
        {
            Ok(resp) => {
                let networks = parse_cops_scan(&resp);
                push_log(
                    "INFO",
                    "Scan",
                    &format!("网络扫描完成，发现 {} 个网络", networks.len()),
                );
                networks
            }
            Err(e) => {
                push_log("ERROR", "Scan", &format!("网络扫描失败: {}", e));
                vec![]
            }
        }
    }

    async fn send_sms_msg(&self, recipient: &str, message: &str) -> bool {
        // 号码去除危险控制字符并清理首尾空白；正文仅剥离 0x1A，保留合法换行
        let recipient = sanitize_at_param(recipient).trim().to_string();
        let message = sanitize_sms_body(message);

        if recipient.is_empty() || message.is_empty() {
            push_log("WARN", "SMS", "收件人号码或正文为空，取消发送");
            return false;
        }

        match sms_hex_body_if_needed(&message) {
            // GSM 7-bit：全英文字符，直接文本模式下发
            None => {
                if send_at_command_inner(&self.serial_path, "AT+CMGF=1")
                    .await
                    .is_err()
                {
                    return false;
                }
                let _ = send_at_command_inner(&self.serial_path, "AT+CSCS=\"GSM\"").await;
                let _ = send_at_command_inner(&self.serial_path, "AT+CSMP=17,167,0,0").await;

                send_sms_command_inner(
                    &self.serial_path,
                    &format!("AT+CMGS=\"{}\"", recipient),
                    &message,
                    None,
                )
                .await
                .is_ok()
            }
            // UCS2：包含中文或非 GSM 7-bit Unicode 字符
            // 移远模组在文本模式 (AT+CMGF=1) 下发送 UCS2 短信的规范要求：
            // 1. 设置 AT+CSCS="UCS2" 与 AT+CSMP=17,167,0,8 (DCS=8 指定 16-bit UCS2)；
            // 2. 在 CSCS="UCS2" 下，AT+CMGS="<recipient>" 中的手机号必须同时转换为 UCS2 Hex 格式；
            // 3. '>' 提示符后写入正文的 UCS2 十六进制 ASCII 文本字符串（如 "4F60597D"），不可写原始二进制字节；
            // 4. 发送完成后无论成功与否，必须将模组复位回 AT+CSCS="GSM" 与 AT+CSMP=17,167,0,0。
            Some(hex_body) => {
                push_log(
                    "INFO",
                    "SMS",
                    &format!(
                        "检测到非 GSM 字符（如中文），启用 UCS2 编码发送至: {}",
                        recipient
                    ),
                );

                if send_at_command_inner(&self.serial_path, "AT+CMGF=1")
                    .await
                    .is_err()
                {
                    return false;
                }
                if send_at_command_inner(&self.serial_path, "AT+CSCS=\"UCS2\"")
                    .await
                    .is_err()
                {
                    push_log("ERROR", "SMS", "设置 AT+CSCS=\"UCS2\" 失败");
                    return false;
                }
                if send_at_command_inner(&self.serial_path, "AT+CSMP=17,167,0,8")
                    .await
                    .is_err()
                {
                    push_log("ERROR", "SMS", "设置 AT+CSMP=17,167,0,8 失败");
                    let _ = send_at_command_inner(&self.serial_path, "AT+CSCS=\"GSM\"").await;
                    return false;
                }

                // 关键点：CSCS="UCS2" 下号码参数也必须编码为 UCS2 Hex 格式字符串
                let ucs2_recipient = encode_ucs2_hex(&recipient);

                // 关键点：正文以 UCS2 Hex ASCII 字符串经由 --message 写入串口，避免原始字节 NUL/Ctrl+Z 截断
                let result = send_sms_command_inner(
                    &self.serial_path,
                    &format!("AT+CMGS=\"{}\"", ucs2_recipient),
                    &hex_body,
                    None,
                )
                .await
                .is_ok();

                // 无论成功还是失败，均复位字符集与短信参数为 GSM 默认状态
                let _ = send_at_command_inner(&self.serial_path, "AT+CSCS=\"GSM\"").await;
                let _ = send_at_command_inner(&self.serial_path, "AT+CSMP=17,167,0,0").await;

                result
            }
        }
    }

    async fn read_device_info(&self) -> DeviceInfoData {
        let mfr = send_at_get_line(&self.serial_path, "AT+CGMI")
            .await
            .unwrap_or_else(|| "Unknown".to_string());
        let model = send_at_get_line(&self.serial_path, "AT+CGMM")
            .await
            .unwrap_or_else(|| "Unknown".to_string());
        let fw = send_at_get_line(&self.serial_path, "AT+CGMR")
            .await
            .unwrap_or_else(|| "Unknown".to_string());
        let imei = send_at_get_line(&self.serial_path, "AT+CGSN")
            .await
            .unwrap_or_else(|| "Unknown".to_string());
        let serial = imei.clone();
        let hw_ver = "Unknown".to_string();
        let module_type = model.clone();
        let sim_status = send_at_get_line(&self.serial_path, "AT+CPIN?")
            .await
            .and_then(|r| match parse_single_line(&r) {
                Some(ParsedLine::Cpin(cpin)) => Some(cpin.status),
                _ => None,
            })
            .unwrap_or_else(|| "Unknown".to_string());
        let imsi = send_at_get_line(&self.serial_path, "AT+CIMI")
            .await
            .and_then(|r| match parse_single_line(&r) {
                Some(ParsedLine::Cimi(imsi)) => Some(imsi),
                Some(ParsedLine::Other(val)) => Some(val.trim().to_string()),
                _ => None,
            })
            .unwrap_or_default();
        // 部分固件直接返回裸数字 ICCID（无 +QCCID: 前缀），需 Other 兜底
        let iccid = send_at_get_line(&self.serial_path, "AT+QCCID")
            .await
            .and_then(|r| match parse_single_line(&r) {
                Some(ParsedLine::Qccid(iccid)) => Some(iccid),
                Some(ParsedLine::Other(val)) => Some(val.trim().to_string()),
                _ => None,
            })
            .unwrap_or_else(|| "Unknown".to_string());
        let phone = send_at_get_line(&self.serial_path, "AT+CNUM")
            .await
            .and_then(|r| match parse_single_line(&r) {
                Some(ParsedLine::Cnum(cnum)) => Some(cnum.number),
                _ => None,
            })
            .unwrap_or_default();
        let net_status = send_at_get_line(&self.serial_path, "AT+CREG?")
            .await
            .map(|r| parse_net_status(&r))
            .unwrap_or_else(|| "Unknown".to_string());
        let signal_quality = send_at_get_line(&self.serial_path, "AT+CSQ")
            .await
            .map(|r| parse_signal_quality(&r))
            .unwrap_or_else(|| "Unknown".to_string());
        // AT+QTEMP 返回多行传感器列表，必须用完整响应（send_at_get_line 只取首行，
        // 而 cpuss/mdmss 通常不在首行，会导致温度恒为 "-- °C"）
        let temperature = send_at_command_inner(&self.serial_path, "AT+QTEMP")
            .await
            .ok()
            .and_then(|r| parse_qtemp_temperature(&r))
            .unwrap_or_else(|| "-- °C".to_string());

        let bands = query_device_bands(&self.serial_path).await;

        DeviceInfoData {
            manufacturer: mfr,
            model,
            firmware: fw,
            imei,
            serial,
            hw_version: hw_ver,
            module_type,
            sim_status,
            imsi,
            iccid,
            phone,
            net_status,
            signal_quality,
            temperature,
            bands,
        }
    }

    async fn send_reboot(&self) {
        let _ = send_at_command_inner(&self.serial_path, "AT+CFUN=1,1").await;
    }

    async fn send_factory_reset(&self) {
        let _ = send_at_command_inner(&self.serial_path, "AT&F0").await;
    }

    async fn set_airplane_mode(&self, on: bool) {
        let cfun_val = if on { "4" } else { "1" };
        let _ = send_at_command_inner(&self.serial_path, &format!("AT+CFUN={}", cfun_val)).await;
    }

    async fn set_band_lock(&self, is_nr5g: bool, bands: &str) -> Result<String, String> {
        let sanitized = sanitize_at_param(bands);
        let is_reset_all = sanitized.is_empty() || sanitized.eq_ignore_ascii_case("all");

        if is_nr5g {
            let b = if is_reset_all {
                self.profile.default_nr_bands.to_string()
            } else {
                sanitized
            };
            // 5G NR 频段在移远模组（RM502Q-AE / RM520N）上分为 SA (`nr5g_band`) 与 NSA (`nsa_nr5g_band`)，
            // 仅下发 nr5g_band 会导致 5G NSA 锁频与恢复全频段失效。
            let sa_cmd = format!("AT+QNWPREFCFG=\"nr5g_band\",{}", b);
            let nsa_cmd = format!("AT+QNWPREFCFG=\"nsa_nr5g_band\",{}", b);

            let mut sa_res = send_at_command_inner(&self.serial_path, &sa_cmd).await;
            let mut nsa_res = send_at_command_inner(&self.serial_path, &nsa_cmd).await;

            // 部分早期 RM502Q-AE 固件 NV 未开放 n25，恢复全频段若报错则自动剔除 n25 回退重试
            if is_reset_all && (sa_res.is_err() || nsa_res.is_err()) {
                if let Some(fallback_b) = strip_band_from_list(&b, "25") {
                    if sa_res.is_err() {
                        push_log("WARN", "Band", "nr5g_band 恢复失败，剔除 n25 后重试");
                        sa_res = send_at_command_inner(
                            &self.serial_path,
                            &format!("AT+QNWPREFCFG=\"nr5g_band\",{}", fallback_b),
                        )
                        .await;
                    }
                    if nsa_res.is_err() {
                        push_log("WARN", "Band", "nsa_nr5g_band 恢复失败，剔除 n25 后重试");
                        nsa_res = send_at_command_inner(
                            &self.serial_path,
                            &format!("AT+QNWPREFCFG=\"nsa_nr5g_band\",{}", fallback_b),
                        )
                        .await;
                    }
                }
            }

            match (sa_res, nsa_res) {
                (Ok(r), Ok(_)) => Ok(r),
                (Ok(_), Err(e)) => {
                    push_log("WARN", "Band", &format!("nr5g_band 成功，nsa_nr5g_band 未生效: {}", e));
                    Ok("SA 频段已应用（NSA 频段未全部支持）".to_string())
                }
                (Err(e), Ok(_)) => {
                    push_log("WARN", "Band", &format!("nsa_nr5g_band 成功，nr5g_band 未生效: {}", e));
                    Ok("NSA 频段已应用（SA 频段未全部支持）".to_string())
                }
                (Err(e1), Err(e2)) => Err(format!("5G 频段设置失败: SA({}) / NSA({})", e1, e2)),
            }
        } else {
            let b = if is_reset_all {
                self.profile.default_lte_bands.to_string()
            } else {
                sanitized
            };
            let cmd = format!("AT+QNWPREFCFG=\"lte_band\",{}", b);
            match send_at_command_inner(&self.serial_path, &cmd).await {
                Ok(r) => Ok(r),
                Err(err) => {
                    // 部分 RM502Q-AE 固件/MBN 未开放 LAA B46，恢复全频段若报错则自动剔除 B46 重试
                    if is_reset_all {
                        if let Some(fallback_b) = strip_band_from_list(&b, "46") {
                            push_log("WARN", "Band", "lte_band 恢复失败，剔除 B46 (LAA) 后重试");
                            return send_at_command_inner(
                                &self.serial_path,
                                &format!("AT+QNWPREFCFG=\"lte_band\",{}", fallback_b),
                            )
                            .await;
                        }
                    }
                    Err(err)
                }
            }
        }
    }

    async fn set_cell_lock(
        &self,
        tech: &str,
        pci: u32,
        earfcn: u32,
        band: Option<u32>,
        enable: bool,
    ) -> Result<String, String> {
        let (primary_cmd, fallback_cmd) =
            build_cell_lock_commands(self.profile, tech, pci, earfcn, band, enable)?;
        match send_at_command_inner(&self.serial_path, &primary_cmd).await {
            Ok(resp) => Ok(resp),
            Err(first_err) => {
                if let Some(fb) = fallback_cmd {
                    push_log(
                        "WARN",
                        "CellLock",
                        &format!("{} 执行失败 ({})，尝试兼容指令 {}", primary_cmd, first_err, fb),
                    );
                    send_at_command_inner(&self.serial_path, &fb).await
                } else {
                    Err(first_err)
                }
            }
        }
    }

    async fn get_diagnostics(&self, diag: &DiagnosticType) -> Result<String, String> {
        match diag {
            DiagnosticType::Neighbour => {
                send_at_command_inner(&self.serial_path, "AT+QENG=\"neighbourcell\"").await
            }
            DiagnosticType::Qlts => match send_at_command_inner(&self.serial_path, "AT+QLTS=2").await
            {
                Ok(res) => Ok(res),
                Err(_) => send_at_command_inner(&self.serial_path, "AT+QLTS").await,
            },
            DiagnosticType::MbnList => {
                send_at_command_inner(&self.serial_path, "AT+QMBNCFG=\"List\"").await
            }
            DiagnosticType::AutoSelQuery => {
                send_at_command_inner(&self.serial_path, "AT+QMBNCFG=\"AutoSel\"").await
            }
        }
    }

    async fn poll_telemetry(&self) -> TelemetryData {
        let mut telemetry = TelemetryData::default();

        if let Ok(cgpaddr_resp) = send_at_command_inner(&self.serial_path, "AT+CGPADDR").await {
            parse_cgpaddr(&cgpaddr_resp, &mut telemetry);
        }
        if let Ok(qeng_resp) =
            send_at_command_inner(&self.serial_path, "AT+QENG=\"servingcell\"").await
        {
            parse_qeng(&qeng_resp, &mut telemetry);
        }
        if let Ok(qcainfo_resp) = send_at_command_inner(&self.serial_path, "AT+QCAINFO").await {
            parse_qcainfo(&qcainfo_resp, &mut telemetry);
        }
        if let Ok(cpin_resp) = send_at_command_inner(&self.serial_path, "AT+CPIN?").await {
            if let Some(status) = cpin_resp.lines().find_map(|l| match parse_single_line(l) {
                Some(ParsedLine::Cpin(cpin)) if !cpin.status.is_empty() => Some(cpin.status),
                _ => None,
            }) {
                telemetry.sim_status = Some(status);
            }
        }
        if let Ok(qtemp_resp) = send_at_command_inner(&self.serial_path, "AT+QTEMP").await {
            if let Some(temp) = parse_qtemp_temperature(&qtemp_resp) {
                telemetry.temperature = Some(temp);
            }
        }

        telemetry.traffic_stats = send_at_command_inner(&self.serial_path, "AT+QGDNRCNT?")
            .await
            .ok()
            .and_then(|r| {
                r.lines().find_map(|l| match parse_single_line(l) {
                    Some(ParsedLine::TrafficStats(stats)) => Some(format!(
                        "TX {} / RX {}",
                        format_bytes(stats.tx_bytes),
                        format_bytes(stats.rx_bytes)
                    )),
                    _ => None,
                })
            });
        if telemetry.traffic_stats.is_none() {
            telemetry.traffic_stats = send_at_command_inner(&self.serial_path, "AT+QGDAT?")
                .await
                .ok()
                .and_then(|r| {
                    r.lines().find_map(|l| match parse_single_line(l) {
                        Some(ParsedLine::TrafficStats(stats)) => Some(format!(
                            "TX {} / RX {}",
                            format_bytes(stats.tx_bytes),
                            format_bytes(stats.rx_bytes)
                        )),
                        _ => None,
                    })
                });
        }

        telemetry
    }

    async fn read_static_info(&self) -> (String, String, String, String) {
        push_log("INFO", "System", "开始获取静态信息...");

        push_log("INFO", "System", "[1/4] 获取固件版本 (AT+CGMR)...");
        let firmware_version = send_at_get_line(&self.serial_path, "AT+CGMR")
            .await
            .unwrap_or_else(|| "NA".to_string());

        push_log("INFO", "System", "[2/4] 获取 SIM 槽位 (AT+QUIMSLOT?)...");
        let mut active_sim = String::new();
        if let Ok(resp) = send_at_command_inner(&self.serial_path, "AT+QUIMSLOT?").await {
            if let Some(slot_name) = resp.lines().find_map(|l| match parse_single_line(l) {
                Some(ParsedLine::Quimslot(slot_resp)) => Some(format!("SIM {}", slot_resp.slot)),
                _ => None,
            }) {
                active_sim = slot_name;
            }
        }
        if active_sim.is_empty() {
            // 单卡槽模组（如 RM502Q-AE）部分固件不响应 AT+QUIMSLOT?，默认归位到 SIM 1
            active_sim = if self.profile.dual_sim {
                "NA".to_string()
            } else {
                "SIM 1".to_string()
            };
        }

        push_log("INFO", "System", "[3/4] 获取运营商...");
        let network_provider = fetch_network_provider(&self.serial_path).await;

        push_log("INFO", "System", "[4/4] 获取 APN (AT+CGDCONT?)...");
        let mut apn = String::new();
        if let Ok(resp) = send_at_command_inner(&self.serial_path, "AT+CGDCONT?").await {
            let cgdcont_entries: Vec<_> = resp
                .lines()
                .filter_map(|l| match parse_single_line(l) {
                    Some(ParsedLine::Cgdcont(entry)) if !entry.apn.is_empty() => Some(entry),
                    _ => None,
                })
                .collect();

            if let Some(entry) = cgdcont_entries.iter().find(|e| is_valid_data_apn(&e.apn)) {
                apn = entry.apn.clone();
            }

            if apn.is_empty() {
                if let Some(entry) = cgdcont_entries.first() {
                    apn = entry.apn.clone();
                }
            }
        }
        if apn.is_empty() {
            apn = "N/A".to_string();
        }

        push_log(
            "INFO",
            "System",
            &format!(
                "静态信息已获取: FW={}, SIM={}, Provider={}, APN={}",
                firmware_version, active_sim, network_provider, apn
            ),
        );

        (firmware_version, active_sim, network_provider, apn)
    }

    fn device_name(&self) -> &str {
        self.profile.name
    }

    fn device_profile(&self) -> &'static DeviceProfile {
        self.profile
    }

    async fn set_usb_net_mode(&self, mode: u8) -> Result<String, String> {
        validate_usb_net_mode(self.profile, mode)?;
        let cmd = format!("AT+QCFG=\"usbnet\",{}", mode);
        send_at_command_inner(&self.serial_path, &cmd).await
    }

    async fn get_usb_config(&self) -> Result<serde_json::Value, String> {
        let usbnet_resp = send_at_command_inner(&self.serial_path, "AT+QCFG=\"usbnet\"").await;

        // 解析 usbnet（兼容有无冒号后空格；指令失败时 usbnet_supported = false）
        let (usbnet_mode, usbnet_supported) = match &usbnet_resp {
            Ok(resp) => match parse_qcfg_usbnet(resp) {
                Some(mode) => (mode, true),
                None => (0, false),
            },
            Err(_) => (0, false),
        };

        let mode_name = if usbnet_supported {
            match usbnet_mode {
                0 => "RMNET (QMI)",
                1 => "ECM (Linux/Mac免驱)",
                2 => "MBIM (Win10/11原生)",
                3 => "RNDIS (Windows免驱)",
                4 => "NCM (SDX55)",
                5 => "NCM (SDX62 高速网卡)",
                _ => "Unknown",
            }
        } else {
            "N/A (指令不支持)"
        };

        Ok(serde_json::json!({
            "usbnet_mode": usbnet_mode,
            "usbnet_name": mode_name,
            "usbnet_supported": usbnet_supported,
            "supported_modes": self.profile.supported_usb_modes
        }))
    }

    async fn set_sim_slot(&self, slot: u32) -> Result<String, String> {
        validate_sim_slot(self.profile, slot)?;
        send_at_command_inner(&self.serial_path, &format!("AT+QUIMSLOT={}", slot)).await
    }

    async fn get_mbn_list(&self) -> Result<Vec<serde_json::Value>, String> {
        let resp = send_at_command_inner(&self.serial_path, "AT+QMBNCFG=\"List\"").await?;
        let entries: Vec<serde_json::Value> = resp
            .lines()
            .filter_map(|line| match parse_single_line(line.trim()) {
                Some(ParsedLine::Qmbncfg(e)) => {
                    Some(serde_json::json!({ "index": e.index, "state": e.state, "name": e.name }))
                }
                _ => None,
            })
            .collect();
        if entries.is_empty() {
            Err(format!("未解析到 MBN 列表: {}", resp.trim()))
        } else {
            Ok(entries)
        }
    }

    async fn set_mbn(&self, name: &str) -> Result<String, String> {
        let name = sanitize_at_param(name);
        if name.is_empty() {
            return Err("MBN 名称不能为空".to_string());
        }
        send_at_command_inner(
            &self.serial_path,
            &format!("AT+QMBNCFG=\"Select\",\"{}\"", name),
        )
        .await
    }
}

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
fn strip_band_from_list(bands: &str, target: &str) -> Option<String> {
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
