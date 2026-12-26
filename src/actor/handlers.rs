//! Actor 单条 AT 请求分发处理。

use std::sync::Arc;
use std::time::Duration;

use super::action::{AtAction, AtRequest, DiagnosticType};
use crate::at::{
    builder::sanitize_at_param, decode_cmgl_body, normalize_at_command, parse_qeng_neighbour,
};
use crate::backend::{
    HardwareBackend, ImeiParseResult, at_exec_failed, at_response_preview, parse_egmr_response,
};
use crate::logger::push_log;

/// 处理单个 channel 消息
pub async fn handle_channel_req(
    req: Option<AtRequest>,
    backend: &Arc<dyn HardwareBackend>,
    interval_secs: &mut u64,
    interval: &mut tokio::time::Interval,
    current_interval_secs: &mut u64,
) -> bool {
    match req {
        Some(r) => {
            handle_at_request(r, backend, interval_secs, interval, current_interval_secs).await;
            true
        }
        None => false,
    }
}

/// 处理单个 AT 请求
pub async fn handle_at_request(
    req: AtRequest,
    backend: &Arc<dyn HardwareBackend>,
    interval_secs: &mut u64,
    interval: &mut tokio::time::Interval,
    current_interval_secs: &mut u64,
) {
    match req.action {
        AtAction::ManualAt(cmd) => {
            let cmd = normalize_at_command(&cmd);
            push_log("INFO", "Actor", &format!("顺序执行手动 AT: {}", cmd));
            let response = backend.exec_raw_at(&cmd).await;
            let _ = req
                .resp_tx
                .send(serde_json::json!({ "type": "at_res", "data": response }));
        }
        AtAction::SetInterval(secs) => {
            let new_secs = secs.max(3);
            *interval_secs = new_secs;
            *current_interval_secs = new_secs;
            *interval = tokio::time::interval(Duration::from_secs(*interval_secs));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            interval.tick().await;
            push_log(
                "INFO",
                "Settings",
                &format!("轮询间隔已调整为 {} 秒", new_secs),
            );
            let _ = req.resp_tx.send(serde_json::json!({
                "type": "settings_log",
                "data": { "msg": format!("轮询间隔已调整为 {} 秒", new_secs) }
            }));
        }
        AtAction::GetSmsList => {
            push_log("INFO", "Actor", "读取短信列表...");
            let resp = backend.read_sms_list().await;
            let decoded = decode_cmgl_body(&resp);
            let _ = req
                .resp_tx
                .send(serde_json::json!({ "type": "sms_list", "data": decoded }));
        }
        AtAction::SetApn(apn, user, pass, auth_type) => {
            push_log("INFO", "Actor", &format!("配置 APN: {}", apn));
            let res = backend.configure_apn(&apn, &user, &pass, auth_type).await;
            let (success, msg) = match res {
                Ok(m) => (true, m),
                Err(e) => (false, e),
            };
            let _ = req.resp_tx.send(serde_json::json!({
                "type": "network_status",
                "data": {
                    "status": if success { "APN settings applied" } else { "APN settings failed" },
                    "success": success,
                    "msg": msg,
                    "apn": apn
                }
            }));
        }
        AtAction::SetNetworkMode(mode) => {
            push_log("INFO", "Actor", &format!("切换网络模式为: {}", mode));
            let res = backend.set_network_mode_pref(&mode).await;
            let _ = req.resp_tx.send(serde_json::json!({
                "type": "network_status",
                "data": { "success": res.is_ok(), "msg": res.unwrap_or_else(|e| e) }
            }));
        }
        AtAction::NetConnect(connect) => {
            push_log(
                "INFO",
                "Actor",
                &format!("拨号控制: {}", if connect { "连接" } else { "断开" }),
            );
            let res = backend.set_data_session(connect).await;
            let (success, msg) = match res {
                Ok(m) => (true, m),
                Err(e) => (false, e),
            };
            let _ = req.resp_tx.send(serde_json::json!({
                "type": "network_status",
                "data": {
                    "status": format!("{} command {}", if connect { "Connect" } else { "Disconnect" }, if success { "sent" } else { "failed" }),
                    "success": success,
                    "msg": msg
                }
            }));
        }
        AtAction::NetworkScan => {
            push_log("INFO", "Actor", "开始扫描可用网络...");
            let networks = backend.scan_available_networks().await;
            let _ = req.resp_tx.send(serde_json::json!({
                "type": "scan_result",
                "data": { "status": "Scan complete.", "networks": networks }
            }));
        }
        AtAction::SendSms(recipient, message) => {
            push_log("INFO", "Actor", &format!("发送短信至: {}", recipient));
            let success = backend.send_sms_msg(&recipient, &message).await;
            let _ = req.resp_tx.send(serde_json::json!({
                "type": "sms_sent",
                "data": { "status": if success { "SMS sent successfully" } else { "SMS failed" }, "recipient": recipient }
            }));
        }
        AtAction::GetDeviceInfo => {
            push_log("INFO", "Actor", "获取设备详细信息...");
            let info = backend.read_device_info().await;
            let _ = req.resp_tx.send(serde_json::json!({
                "type": "device_info",
                "data": {
                    "manufacturer": info.manufacturer,
                    "model": info.model,
                    "firmware_version": info.firmware,
                    "imei": info.imei,
                    "serial": info.serial,
                    "hw_version": info.hw_version,
                    "module_type": info.module_type,
                    "sim_status": info.sim_status,
                    "imsi": info.imsi,
                    "iccid": info.iccid,
                    "phone": info.phone,
                    "net_status": info.net_status,
                    "signal": info.signal_quality,
                    "temperature": info.temperature,
                    "bands": info.bands,
                    "max_rate": "--",
                    "volte": "--",
                    "gnss": "--"
                }
            }));
        }
        AtAction::Reboot => {
            push_log("WARN", "System", "重启模组指令已下发");
            backend.send_reboot().await;
            let _ = req.resp_tx.send(serde_json::json!({
                "type": "settings_log",
                "data": { "msg": "Reboot command sent to module." }
            }));
        }
        AtAction::FactoryReset => {
            push_log("WARN", "System", "模组恢复出厂设置指令已下发");
            backend.send_factory_reset().await;
            let _ = req.resp_tx.send(serde_json::json!({
                "type": "settings_log",
                "data": { "msg": "Factory reset command sent to module." }
            }));
        }
        AtAction::FlightMode(on) => {
            push_log(
                "INFO",
                "System",
                &format!("飞行模式状态改变: {}", if on { "开启" } else { "关闭" }),
            );
            backend.set_airplane_mode(on).await;
            let _ = req.resp_tx.send(serde_json::json!({
                "type": "settings_log",
                "data": { "msg": format!("Flight mode turned {}", if on { "ON" } else { "OFF" }) }
            }));
        }
        AtAction::SetBandLock { is_nr5g, bands } => {
            push_log(
                "INFO",
                "Actor",
                &format!("设置频段锁定: is_nr5g={}, bands={}", is_nr5g, bands),
            );
            let res = backend.set_band_lock(is_nr5g, &bands).await;
            let _ = req.resp_tx.send(serde_json::json!({
                "type": "band_lock_res",
                "data": { "success": res.is_ok(), "msg": res.unwrap_or_else(|e| e) }
            }));
        }
        AtAction::SetCellLock {
            tech,
            pci,
            earfcn,
            band,
            enable,
        } => {
            push_log(
                "INFO",
                "Actor",
                &format!(
                    "设置小区锁定: tech={}, pci={}, earfcn={}, band={:?}, enable={}",
                    tech, pci, earfcn, band, enable
                ),
            );
            let res = backend
                .set_cell_lock(&tech, pci, earfcn, band, enable)
                .await;
            let _ = req.resp_tx.send(serde_json::json!({
                "type": "cell_lock_res",
                "data": { "success": res.is_ok(), "msg": res.unwrap_or_else(|e| e) }
            }));
        }
        AtAction::GetDiagnostics(diag) => {
            push_log("INFO", "Actor", &format!("获取诊断信息: {}", diag));
            let res = backend.get_diagnostics(&diag).await;
            match diag {
                DiagnosticType::Neighbour => {
                    let raw = res.clone().unwrap_or_default();
                    let cells = parse_qeng_neighbour(&raw);
                    let _ = req.resp_tx.send(serde_json::json!({
                        "type": "diagnostics_res",
                        "data": {
                            "success": res.is_ok(),
                            "msg": res.unwrap_or_else(|e| e),
                            "data": {
                                "raw": raw,
                                "cells": cells,
                            }
                        }
                    }));
                }
                _ => {
                    let data = res
                        .as_ref()
                        .ok()
                        .map(|r| serde_json::Value::String(r.clone()))
                        .unwrap_or(serde_json::Value::Null);
                    let _ = req.resp_tx.send(serde_json::json!({
                        "type": "diagnostics_res",
                        "data": { "success": res.is_ok(), "msg": res.unwrap_or_else(|e| e), "data": data }
                    }));
                }
            }
        }
        AtAction::SetUsbNetMode(mode) => {
            push_log("INFO", "Actor", &format!("设置 USB 网络模式为: {}", mode));
            let res = backend.set_usb_net_mode(mode).await;

            // 设置成功后主动回读当前配置，随响应一并推送，替代前端固定延时轮询
            let config = if res.is_ok() {
                match backend.get_usb_config().await {
                    Ok(c) => Some(c),
                    Err(e) => {
                        push_log(
                            "WARN",
                            "Actor",
                            &format!("设置 USB 模式后回读配置失败: {}", e),
                        );
                        None
                    }
                }
            } else {
                None
            };

            let _ = req.resp_tx.send(serde_json::json!({
                "type": "usb_net_res",
                "data": {
                    "success": res.is_ok(),
                    "msg": res.unwrap_or_else(|e| e),
                    "note": "注意：USB 模式修改后通常需要重启模组方可生效！",
                    "config": config
                }
            }));
        }
        AtAction::GetUsbConfig => {
            push_log("INFO", "Actor", "获取 USB 配置信息...");
            match backend.get_usb_config().await {
                Ok(data) => {
                    let _ = req.resp_tx.send(serde_json::json!({
                        "type": "usb_config_info",
                        "data": { "success": true, "config": data }
                    }));
                }
                Err(e) => {
                    let _ = req.resp_tx.send(serde_json::json!({
                        "type": "usb_config_info",
                        "data": { "success": false, "error": e }
                    }));
                }
            }
        }
        AtAction::SetSimSlot(slot) => {
            push_log("INFO", "Actor", &format!("切换 SIM 卡槽为: {}", slot));
            let res = backend.set_sim_slot(slot).await;
            let (success, msg) = match res {
                Ok(_) => (true, "OK".to_string()),
                Err(e) => (false, e),
            };
            let _ = req.resp_tx.send(serde_json::json!({
                "type": "sim_slot_res",
                "data": {
                    "success": success,
                    "slot": slot,
                    "msg": msg,
                    "note": "切换卡槽后需重启模组方可生效"
                }
            }));
        }
        AtAction::GetMbnList => {
            push_log("INFO", "Actor", "查询 MBN 列表...");
            match backend.get_mbn_list().await {
                Ok(list) => {
                    let _ = req.resp_tx.send(serde_json::json!({
                        "type": "mbn_list_res",
                        "data": { "success": true, "list": list }
                    }));
                }
                Err(e) => {
                    let _ = req.resp_tx.send(serde_json::json!({
                        "type": "mbn_list_res",
                        "data": { "success": false, "msg": e }
                    }));
                }
            }
        }
        AtAction::SetMbn(name) => {
            push_log("INFO", "Actor", &format!("选择 MBN: {}", name));
            let res = backend.set_mbn(&name).await;
            let (success, msg) = match res {
                Ok(_) => (true, "OK".to_string()),
                Err(e) => (false, e),
            };
            let _ = req.resp_tx.send(serde_json::json!({
                "type": "mbn_set_res",
                "data": {
                    "success": success,
                    "msg": msg,
                    "note": "选择 MBN 后需重启模组方可生效"
                }
            }));
        }
        AtAction::SetMbnAutoSel(on) => {
            if backend.device_profile().is_mt5700() {
                let _ = req.resp_tx.send(serde_json::json!({
                    "type": "mbn_set_res",
                    "data": { "success": false, "msg": "MT5700M 不支持 Quectel MBN AutoSel 指令" }
                }));
                return;
            }
            push_log(
                "INFO",
                "Actor",
                &format!("MBN AutoSel 切换: {}", if on { "启用" } else { "禁用" }),
            );
            let cmd = format!("AT+QMBNCFG=\"AutoSel\",{}", if on { 1 } else { 0 });
            let res = backend.exec_raw_at(&cmd).await;
            let ok = !at_exec_failed(&res);
            let _ = req.resp_tx.send(serde_json::json!({
                "type": "mbn_set_res",
                "data": {
                    "success": ok,
                    "msg": if ok {
                        (if on { "MBN AutoSel 已启用" } else { "MBN AutoSel 已禁用（锁定当前 MBN）" }).to_string()
                    } else { at_response_preview(&res).to_string() }
                }
            }));
        }
        AtAction::DeactivateMbn => {
            if backend.device_profile().is_mt5700() {
                let _ = req.resp_tx.send(serde_json::json!({
                    "type": "mbn_set_res",
                    "data": { "success": false, "msg": "MT5700M 不支持 Quectel MBN 停用指令", "note": "" }
                }));
                return;
            }
            push_log("INFO", "Actor", "停用当前 MBN");
            let res = backend.exec_raw_at("AT+QMBNCFG=\"Deactivate\"").await;
            let ok = !at_exec_failed(&res);
            let _ = req.resp_tx.send(serde_json::json!({
                "type": "mbn_set_res",
                "data": {
                    "success": ok,
                    "msg": if ok { "当前 MBN 已停用".to_string() } else { at_response_preview(&res).to_string() },
                    "note": if ok { "需重启模组方可生效" } else { "" }
                }
            }));
        }
        AtAction::ReadImei => {
            if backend.device_profile().is_mt5700() {
                let raw = backend.exec_raw_at("AT+CGSN").await;
                let imei = crate::backend::extract_first_data_line(&raw)
                    .filter(|s| s.len() == 15 && s.chars().all(|c| c.is_ascii_digit()));
                let _ = req.resp_tx.send(serde_json::json!({
                    "type": "imei_res",
                    "data": ImeiParseResult {
                        kind: "read".to_string(),
                        success: imei.is_some(),
                        imei,
                    }
                }));
                return;
            }
            push_log("INFO", "Actor", "读取 IMEI...");
            let raw = backend.exec_raw_at("AT+EGMR=0,7").await;
            let parsed = parse_egmr_response(&raw).unwrap_or(ImeiParseResult {
                kind: "read".to_string(),
                success: false,
                imei: None,
            });
            let _ = req
                .resp_tx
                .send(serde_json::json!({ "type": "imei_res", "data": parsed }));
        }
        AtAction::WriteImei(imei) => {
            if backend.device_profile().is_mt5700() {
                let _ = req.resp_tx.send(serde_json::json!({
                    "type": "imei_res",
                    "data": { "kind": "write", "success": false, "imei": null, "msg": "MT5700M 不支持 AT+EGMR 写入 IMEI" }
                }));
                return;
            }
            let imei = sanitize_at_param(&imei);
            if imei.len() != 15 || !imei.chars().all(|c| c.is_ascii_digit()) {
                let _ = req.resp_tx.send(serde_json::json!({
                    "type": "imei_res",
                    "data": { "kind": "write", "success": false, "imei": null, "msg": "IMEI 必须为 15 位纯数字" }
                }));
                return;
            }
            push_log("INFO", "Actor", &format!("写入 IMEI: {}", imei));
            let raw = backend
                .exec_raw_at(&format!("AT+EGMR=1,7,\"{}\"", imei))
                .await;
            let parsed = parse_egmr_response(&raw).unwrap_or_else(|| {
                // 无回显时模组写入成功仅返回 OK（不含 AT+EGMR 回显）
                let ok = !at_exec_failed(&raw) && raw.lines().any(|l| l.trim() == "OK");
                ImeiParseResult {
                    kind: "write".to_string(),
                    success: ok,
                    imei: None,
                }
            });
            let _ = req
                .resp_tx
                .send(serde_json::json!({ "type": "imei_res", "data": parsed }));
        }
        AtAction::SetEthConfig { driver, pcie_rc } => {
            let profile = backend.device_profile();
            if !profile.has_eth_driver {
                let msg = format!(
                    "当前模组 ({}) 不支持 M.2 PCIe 转网口驱动 (AT+QETH=\"eth_driver\")",
                    profile.name
                );
                push_log("WARN", "Actor", &msg);
                let _ = req.resp_tx.send(serde_json::json!({
                    "type": "eth_res",
                    "data": { "success": false, "msg": msg }
                }));
                return;
            }
            let driver = sanitize_at_param(&driver);
            if !matches!(driver.as_str(), "r8125" | "r8168" | "aqc107") {
                let _ = req.resp_tx.send(serde_json::json!({
                    "type": "eth_res",
                    "data": { "success": false, "msg": format!("不支持的网卡驱动: {}", driver) }
                }));
                return;
            }
            push_log(
                "INFO",
                "Actor",
                &format!("开始原子配置网口: driver={}, pcie_rc={}", driver, pcie_rc),
            );

            // 步骤 1: 加载网卡 PHY 驱动
            let r1 = backend
                .exec_raw_at(&format!("AT+QETH=\"eth_driver\",\"{}\",1", driver))
                .await;
            if at_exec_failed(&r1) {
                let _ = req.resp_tx.send(serde_json::json!({
                    "type": "eth_res",
                    "data": { "success": false, "msg": format!("加载网卡驱动失败: {}", r1.trim()) }
                }));
                return;
            }

            // 步骤 2: 配置 PCIe 总线模式
            let r2 = backend
                .exec_raw_at(&format!(
                    "AT+QCFG=\"pcie/mode\",{}",
                    if pcie_rc { 1 } else { 0 }
                ))
                .await;
            if at_exec_failed(&r2) {
                let _ = req.resp_tx.send(serde_json::json!({
                    "type": "eth_res",
                    "data": { "success": false, "msg": format!("设置 PCIe 模式失败: {}", r2.trim()) }
                }));
                return;
            }

            // 步骤 3: PCIe RC 主机模式时启用数据通道
            if pcie_rc {
                let r3 = backend.exec_raw_at("AT+QCFG=\"data_interface\",1,0").await;
                if at_exec_failed(&r3) {
                    let _ = req.resp_tx.send(serde_json::json!({
                        "type": "eth_res",
                        "data": { "success": false, "msg": format!("设置数据通道失败: {}", r3.trim()) }
                    }));
                    return;
                }
            }

            let _ = req.resp_tx.send(serde_json::json!({
                "type": "eth_res",
                "data": { "success": true, "msg": "网口配置全部下发成功，请热重启 (CFUN=1,1) 或断电重启使网卡生效" }
            }));
        }
        AtAction::SetIpptConfig { mode } => {
            if backend.device_profile().is_mt5700() {
                let _ = req.resp_tx.send(serde_json::json!({
                    "type": "ippt_res",
                    "data": { "success": false, "msg": "MT5700M 不支持 Quectel AT+QMAP IP 直通指令" }
                }));
                return;
            }
            if !matches!(mode.as_str(), "dmz" | "nat") {
                let _ = req.resp_tx.send(serde_json::json!({
                    "type": "ippt_res",
                    "data": { "success": false, "msg": format!("无效的直通模式 (仅支持 dmz/nat): {}", mode) }
                }));
                return;
            }
            push_log(
                "INFO",
                "Actor",
                &format!("开始原子配置 IP 直通: mode={}", mode),
            );

            // 步骤 1: 开启网口自动拨号
            let r1 = backend.exec_raw_at("AT+QMAPWAC=1").await;
            if at_exec_failed(&r1) {
                let _ = req.resp_tx.send(serde_json::json!({
                    "type": "ippt_res",
                    "data": { "success": false, "msg": format!("开启自动拨号失败: {}", r1.trim()) }
                }));
                return;
            }

            // 步骤 2: 下发 LANIP 地址池
            let lanip = if mode == "dmz" {
                "AT+QMAP=\"LANIP\",192.168.225.2,192.168.225.2,192.168.225.1,1"
            } else {
                "AT+QMAP=\"LANIP\",192.168.225.20,192.168.225.100,192.168.225.1,1"
            };
            let r2 = backend.exec_raw_at(lanip).await;
            if at_exec_failed(&r2) {
                let _ = req.resp_tx.send(serde_json::json!({
                    "type": "ippt_res",
                    "data": { "success": false, "msg": format!("设置 LANIP 失败: {}", r2.trim()) }
                }));
                return;
            }

            // 步骤 3: 下发 DMZ 映射 / 关闭 DMZ
            let dmz = if mode == "dmz" {
                "AT+QMAP=\"DMZ\",1,4,192.168.225.2"
            } else {
                "AT+QMAP=\"DMZ\",0"
            };
            let r3 = backend.exec_raw_at(dmz).await;
            if at_exec_failed(&r3) {
                let _ = req.resp_tx.send(serde_json::json!({
                    "type": "ippt_res",
                    "data": { "success": false, "msg": format!("设置 DMZ 失败: {}", r3.trim()) }
                }));
                return;
            }

            let _ = req.resp_tx.send(serde_json::json!({
                "type": "ippt_res",
                "data": { "success": true, "msg": "直通配置全部下发成功，请热重启 (CFUN=1,1) 或断电重启使配置生效" }
            }));
        }
    }
}
