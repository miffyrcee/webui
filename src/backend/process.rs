//! 内置 `atcmd` 子命令进程 IO 驱动与 AT 响应通用处理（零锁 — Actor 串行化保证互斥）。

use std::time::Duration;

use serde::Serialize;

use crate::at::{decode_hex_ucs2, parser::ParsedLine};
use crate::atcmd::ATCMD_SUBCOMMAND;
use crate::logger::push_log;

/// 构造调用自身进程 `atcmd` 子命令的参数列表（便于单元测试校验）
pub fn build_atcmd_args(
    serial_path: &str,
    cmd: &str,
    sms_message: Option<&str>,
    hex_body: Option<&str>,
) -> Vec<String> {
    let mut args = vec![
        ATCMD_SUBCOMMAND.to_string(),
        "-p".to_string(),
        serial_path.to_string(),
    ];
    if let Some(message) = sms_message {
        args.push(format!("--message={}", message));
    }
    if let Some(hex) = hex_body {
        args.push("--hex-body".to_string());
        args.push(hex.to_string());
    }
    args.push("--".to_string());
    args.push(cmd.to_string());
    args
}

pub fn spawn_atcmd(
    serial_path: &str,
    cmd: &str,
    sms_message: Option<&str>,
    hex_body: Option<&str>,
) -> Result<tokio::process::Child, String> {
    let exe_path =
        std::env::current_exe().map_err(|e| format!("获取当前可执行文件路径失败: {}", e))?;
    let args = build_atcmd_args(serial_path, cmd, sms_message, hex_body);

    let mut command = tokio::process::Command::new(exe_path);
    command
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("atcmd子进程启动失败: {}", e))
}

/// IMEI (AT+EGMR) 响应解析结果
#[derive(Debug, PartialEq, Serialize)]
pub struct ImeiParseResult {
    pub kind: String,
    pub success: bool,
    pub imei: Option<String>,
}

/// 从 AT+EGMR 原始响应中提取 IMEI 数字串（如 `+EGMR: "866355057849136"`）
pub fn extract_egmr_imei(raw: &str) -> Option<String> {
    let marker = "+EGMR:";
    let pos = raw.find(marker)?;
    let rest = raw[pos + marker.len()..]
        .trim_start()
        .trim_start_matches('"');
    let imei: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if imei.is_empty() { None } else { Some(imei) }
}

/// 解析 AT+EGMR 响应（读取/写入 IMEI），返回 None 表示非 EGMR 响应
pub fn parse_egmr_response(raw: &str) -> Option<ImeiParseResult> {
    // 1. 优先尝试提取 IMEI：只要包含 +EGMR: 响应头，无论是否有命令回显均判定为读取成功
    if let Some(imei) = extract_egmr_imei(raw) {
        return Some(ImeiParseResult {
            kind: "read".to_string(),
            success: true,
            imei: Some(imei),
        });
    }

    // 2. 带有 AT+EGMR 命令回显的场景
    if raw.contains("AT+EGMR") {
        let is_write = raw.contains("AT+EGMR=1,7");
        let kind = if is_write { "write" } else { "read" };
        let has_error = at_exec_failed(raw);
        let success = !has_error && raw.contains("OK");
        return Some(ImeiParseResult {
            kind: kind.to_string(),
            success,
            imei: None,
        });
    }

    None
}

pub fn at_response_has_error(raw: &str) -> bool {
    raw.lines().any(|line| {
        matches!(
            crate::at::parser::parse_single_line(line),
            Some(ParsedLine::Error)
        )
    })
}

/// 判断 `exec_raw_at` 的返回值是否表示命令执行失败。
/// `exec_raw_at` 成功时返回原始 AT 响应（不会以 ERROR 开头）；
/// 失败时统一包装为 `ERROR: ...` 前缀。再叠加原始响应中的 ERROR 行兜底检测。
pub fn at_exec_failed(raw: &str) -> bool {
    raw.trim_start().starts_with("ERROR") || at_response_has_error(raw)
}

pub fn at_response_preview(raw: &str) -> &str {
    raw.lines()
        .find(|line| {
            let trimmed = line.trim();
            let upper = trimmed.to_ascii_uppercase();
            !trimmed.is_empty()
                && !matches!(
                    crate::at::parser::parse_single_line(trimmed),
                    Some(ParsedLine::Ok | ParsedLine::Error)
                )
                && !upper.starts_with("AT+")
                && !upper.starts_with("AT^")
        })
        .unwrap_or(raw)
}

pub async fn send_at_command_inner_with_options(
    serial_path: &str,
    cmd: &str,
    timeout: Duration,
    sms_message: Option<&str>,
    hex_body: Option<&str>,
) -> Result<String, String> {
    use tokio::io::AsyncReadExt;

    let start = std::time::Instant::now();

    let mut child = spawn_atcmd(serial_path, cmd, sms_message, hex_body)?;
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();

    let wait_fut = async {
        let stdout_task = async {
            let mut buf = Vec::new();
            if let Some(ref mut out) = stdout_pipe {
                out.read_to_end(&mut buf).await?;
            }
            Ok::<Vec<u8>, std::io::Error>(buf)
        };
        let stderr_task = async {
            let mut buf = Vec::new();
            if let Some(ref mut err) = stderr_pipe {
                err.read_to_end(&mut buf).await?;
            }
            Ok::<Vec<u8>, std::io::Error>(buf)
        };
        let (status, stdout_res, stderr_res) = tokio::join!(child.wait(), stdout_task, stderr_task);
        Ok::<(std::process::ExitStatus, Vec<u8>, Vec<u8>), std::io::Error>((
            status?,
            stdout_res?,
            stderr_res?,
        ))
    };

    let (status, stdout_bytes, stderr_bytes) = match tokio::time::timeout(timeout, wait_fut).await {
        Ok(Ok(res)) => res,
        Ok(Err(e)) => return Err(format!("atcmd子进程执行失败: {}", e)),
        Err(_) => {
            // 超时后显式终止并等待子进程退出，确保 Windows COM 口句柄被立即释放
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(format!("AT命令超时({}s): {}", timeout.as_secs(), cmd));
        }
    };

    if !status.success() {
        let stderr = String::from_utf8_lossy(&stderr_bytes);
        return Err(format!(
            "atcmd子进程失败 (exit={}): {}",
            status,
            stderr.trim()
        ));
    }

    let raw = String::from_utf8_lossy(&stdout_bytes).into_owned();

    if at_response_has_error(&raw) {
        let elapsed = start.elapsed();
        push_log(
            "WARN",
            "AT",
            &format!("[AT] {} 返回 ERROR ({}ms)", cmd, elapsed.as_millis()),
        );
        return Err(format!("AT命令返回错误: {}", raw.trim()));
    }

    let elapsed = start.elapsed();
    let preview = at_response_preview(&raw);
    push_log(
        "INFO",
        "AT",
        &format!(
            "{} 成功 ({}ms): {}",
            cmd,
            elapsed.as_millis(),
            preview.trim()
        ),
    );
    Ok(raw)
}

pub async fn send_at_command_inner_with_timeout(
    serial_path: &str,
    cmd: &str,
    timeout: Duration,
) -> Result<String, String> {
    send_at_command_inner_with_options(serial_path, cmd, timeout, None, None).await
}

pub async fn send_at_command_inner(serial_path: &str, cmd: &str) -> Result<String, String> {
    send_at_command_inner_with_timeout(serial_path, cmd, Duration::from_secs(10)).await
}

pub async fn send_sms_command_inner(
    serial_path: &str,
    cmd: &str,
    message: &str,
    hex_body: Option<&str>,
) -> Result<String, String> {
    // 当使用 hex_body（UCS2 原始字节）时，不传递 sms_message，
    // 避免 atcmd 子命令的 --message 抢占 `>` prompt 导致 hex_body 被跳过
    let sms_message = if hex_body.is_some() {
        None
    } else {
        Some(message)
    };
    send_at_command_inner_with_options(
        serial_path,
        cmd,
        Duration::from_secs(30),
        sms_message,
        hex_body,
    )
    .await
}

/// 三段式回退获取运营商名称：QSPN → COPS → QENG MCC/MNC
pub async fn fetch_network_provider(serial_path: &str) -> String {
    if let Ok(resp) = send_at_command_inner(serial_path, "AT+QSPN").await
        && let Some(provider) =
            resp.lines()
                .find_map(|l| match crate::at::parser::parse_single_line(l) {
                    Some(ParsedLine::Qspn(qspn)) if !qspn.fnn.is_empty() && qspn.fnn != "????" => {
                        let decoded = decode_hex_ucs2(&qspn.fnn);
                        Some(if decoded.is_empty() {
                            qspn.fnn
                        } else {
                            decoded
                        })
                    }
                    _ => None,
                })
    {
        return provider;
    }

    if let Ok(resp) = send_at_command_inner(serial_path, "AT+COPS?").await
        && let Some(provider) =
            resp.lines()
                .find_map(|l| match crate::at::parser::parse_single_line(l) {
                    Some(ParsedLine::Cops(cops)) => {
                        if let Some(oper) = cops.oper {
                            let trimmed = oper.trim();
                            if !trimmed.is_empty() && trimmed != "????" {
                                let decoded = decode_hex_ucs2(trimmed);
                                return Some(if decoded.is_empty() {
                                    trimmed.to_string()
                                } else {
                                    decoded
                                });
                            }
                        }
                        None
                    }
                    _ => None,
                })
    {
        return provider;
    }

    if let Ok(resp) = send_at_command_inner(serial_path, "AT+QENG=\"servingcell\"").await
        && let Some(mccmnc) = resp
            .lines()
            .find_map(|l| match crate::at::parser::parse_single_line(l) {
                Some(ParsedLine::QengServingCell(cell)) => {
                    Some(format!("{}{}", cell.mcc, cell.mnc))
                }
                _ => None,
            })
    {
        return match mccmnc.as_str() {
            "46000" | "46002" | "46007" => "中国移动".to_string(),
            "46001" => "中国联通".to_string(),
            "46003" | "46011" => "中国电信".to_string(),
            _ => "Unknown".to_string(),
        };
    }

    "Unknown".to_string()
}

/// 将 QCAINFO 的 band 字段分类为 (NR 频段号, LTE 频段号)。
/// 兼容三种固件输出：`"NR5G BAND 41"`、`"LTE BAND 3"`、裸数字（>100 视为 NR），忽略大小写。
fn classify_qcainfo_band(band: &str) -> (Option<u32>, Option<u32>) {
    let upper = band.trim().to_ascii_uppercase();
    if let Some(num) = upper
        .strip_prefix("NR5G BAND ")
        .and_then(|s| s.trim().parse::<u32>().ok())
    {
        (Some(num), None)
    } else if let Some(num) = upper
        .strip_prefix("LTE BAND ")
        .and_then(|s| s.trim().parse::<u32>().ok())
    {
        (None, Some(num))
    } else if let Ok(band_num) = upper.parse::<u32>() {
        if band_num > 100 {
            (Some(band_num), None)
        } else {
            (None, Some(band_num))
        }
    } else {
        (None, None)
    }
}

/// 从 `AT+QCFG="usbnet"` 原始响应中解析模式编号，兼容 `+QCFG: "usbnet",1` 与无空格 `+QCFG:"usbnet",1`。
pub fn parse_qcfg_usbnet(resp: &str) -> Option<u8> {
    resp.lines().find_map(|l| {
        let trimmed = l.trim();
        let body = trimmed
            .strip_prefix("+QCFG:")
            .or_else(|| trimmed.strip_prefix("+qcfg:"))?
            .trim();
        let mut parts = body.split(',');
        let key = parts.next()?.trim().trim_matches('"');
        if !key.eq_ignore_ascii_case("usbnet") {
            return None;
        }
        parts.next()?.trim().trim_matches('"').parse::<u8>().ok()
    })
}

pub async fn query_device_bands(serial_path: &str) -> String {
    let mut nr_bands: Vec<String> = Vec::new();
    let mut lte_bands: Vec<String> = Vec::new();

    if let Ok(resp) = send_at_command_inner(serial_path, "AT+QENG=\"servingcell\"").await {
        for line in resp.lines() {
            let trimmed = line.trim();
            if let Some(ParsedLine::QengServingCell(cell)) =
                crate::at::parser::parse_single_line(trimmed)
            {
                if cell.band.is_empty() || cell.band == "-" {
                    continue;
                }
                if cell.rat.contains("NR5G") {
                    if !nr_bands.contains(&format!("n{}", cell.band)) {
                        nr_bands.push(format!("n{}", cell.band));
                    }
                } else if cell.rat == "LTE" && !lte_bands.contains(&format!("B{}", cell.band)) {
                    lte_bands.push(format!("B{}", cell.band));
                }
            }
        }
    }

    if let Ok(resp) = send_at_command_inner(serial_path, "AT+QCAINFO").await {
        for line in resp.lines() {
            let trimmed = line.trim();
            if let Some(ParsedLine::Qcainfo(entry)) = crate::at::parser::parse_single_line(trimmed)
            {
                let (nr, lte) = classify_qcainfo_band(&entry.band);
                if let Some(num) = nr {
                    let label = format!("n{}", num);
                    if !nr_bands.contains(&label) {
                        nr_bands.push(label);
                    }
                } else if let Some(num) = lte {
                    let label = format!("B{}", num);
                    if !lte_bands.contains(&label) {
                        lte_bands.push(label);
                    }
                }
            }
        }
    }

    nr_bands.sort_by_key(|b| b.trim_start_matches('n').parse::<u32>().unwrap_or(999));
    lte_bands.sort_by_key(|b| b.trim_start_matches('B').parse::<u32>().unwrap_or(999));

    let mut result = Vec::new();
    if !nr_bands.is_empty() {
        result.push(format!("NR {}", nr_bands.join("/")));
    }
    if !lte_bands.is_empty() {
        result.push(format!("LTE {}", lte_bands.join("/")));
    }

    if result.is_empty() {
        "--".to_string()
    } else {
        result.join(", ")
    }
}

/// 从单条 AT 命令原始响应中提取第一条有效业务行。
/// 跳过空白行、命令回显（AT+...）、终止符（OK / ERROR / +CME/+CMS ERROR）及常见启动 URC（RDY / +QIND / +QUSIM）。
pub fn extract_first_data_line(resp: &str) -> Option<String> {
    resp.lines().find_map(|l| {
        let trimmed = l.trim();
        let upper = trimmed.to_ascii_uppercase();
        if trimmed.is_empty()
            || upper == "OK"
            || upper == "ERROR"
            || upper == "RDY"
            || upper.starts_with("AT+")
            || upper.starts_with("AT&")
            || upper.starts_with("AT^")
            || upper.starts_with("+CME ERROR:")
            || upper.starts_with("+CMS ERROR:")
            || upper.starts_with("+QIND:")
            || upper.starts_with("+QUSIM:")
        {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

pub async fn send_at_get_line(serial_path: &str, cmd: &str) -> Option<String> {
    send_at_command_inner(serial_path, cmd)
        .await
        .ok()
        .and_then(|resp| extract_first_data_line(&resp))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_egmr_read_success() {
        let raw = "AT+EGMR=0,7\r\r\n+EGMR: \"866355057849136\"\r\n\r\nOK\r\n";
        assert_eq!(
            parse_egmr_response(raw),
            Some(ImeiParseResult {
                kind: "read".to_string(),
                success: true,
                imei: Some("866355057849136".to_string()),
            })
        );
    }

    #[test]
    fn parse_egmr_read_without_echo_success() {
        // 模组 ATE0（无回显）时的真实响应
        let raw = "\r\n+EGMR: \"866355057849136\"\r\n\r\nOK\r\n";
        assert_eq!(
            parse_egmr_response(raw),
            Some(ImeiParseResult {
                kind: "read".to_string(),
                success: true,
                imei: Some("866355057849136".to_string()),
            })
        );
    }

    #[test]
    fn parse_egmr_write_success() {
        let raw = "AT+EGMR=1,7,\"866355057849136\"\r\r\nOK\r\n";
        assert_eq!(
            parse_egmr_response(raw),
            Some(ImeiParseResult {
                kind: "write".to_string(),
                success: true,
                imei: None,
            })
        );
    }

    #[test]
    fn parse_egmr_read_fail() {
        // exec_raw_at 失败时会包装成 "ERROR: AT命令返回错误: <raw>"
        let raw = "ERROR: AT命令返回错误: AT+EGMR=0,7\r\r\nERROR\r\n";
        assert_eq!(
            parse_egmr_response(raw),
            Some(ImeiParseResult {
                kind: "read".to_string(),
                success: false,
                imei: None,
            })
        );
    }

    #[test]
    fn parse_egmr_write_fail() {
        let raw = "ERROR: AT命令返回错误: AT+EGMR=1,7,\"123\"\r\r\nERROR\r\n";
        assert_eq!(
            parse_egmr_response(raw),
            Some(ImeiParseResult {
                kind: "write".to_string(),
                success: false,
                imei: None,
            })
        );
    }

    #[test]
    fn parse_egmr_read_fail_plain_error() {
        // 防御性覆盖：裸 ERROR 响应（不经过 exec_raw_at 包装）
        let raw = "AT+EGMR=0,7\r\r\nERROR\r\n";
        assert_eq!(
            parse_egmr_response(raw),
            Some(ImeiParseResult {
                kind: "read".to_string(),
                success: false,
                imei: None,
            })
        );
    }

    #[test]
    fn parse_egmr_non_egmr_returns_none() {
        let raw = "AT+CSQ\r\r\n+CSQ: 25,99\r\n\r\nOK\r\n";
        assert_eq!(parse_egmr_response(raw), None);
    }

    #[test]
    fn classify_qcainfo_band_variants() {
        assert_eq!(classify_qcainfo_band("NR5G BAND 41"), (Some(41), None));
        assert_eq!(classify_qcainfo_band("nr5g band 78"), (Some(78), None));
        // 部分固件带 "LTE BAND " 前缀，不可因 parse::<u32>() 失败而丢失
        assert_eq!(classify_qcainfo_band("LTE BAND 3"), (None, Some(3)));
        assert_eq!(classify_qcainfo_band("lte band 7"), (None, Some(7)));
        // 裸数字默认按 LTE 处理（NR 输出带 "NR5G BAND " 前缀，避免 n41/B41 歧义）
        assert_eq!(classify_qcainfo_band("3"), (None, Some(3)));
        // 仅超大数值（>100，如 mmWave n257）才回退判定为 NR
        assert_eq!(classify_qcainfo_band("257"), (Some(257), None));
        assert_eq!(classify_qcainfo_band("-"), (None, None));
    }

    #[test]
    fn extract_first_data_line_skips_urc_and_echo() {
        let raw = "RDY\r\n+QIND: SMS DONE\r\nAT+CGMM\r\nRM502Q-AE\r\nOK\r\n";
        assert_eq!(extract_first_data_line(raw).as_deref(), Some("RM502Q-AE"));
    }

    #[test]
    fn extract_first_data_line_keeps_ok_substring() {
        // 固件或型号名若包含 OK 子串，不应被误判为终止符 OK
        let raw = "AT+CGMR\r\nRM502QOK11A04M4G\r\nOK\r\n";
        assert_eq!(
            extract_first_data_line(raw).as_deref(),
            Some("RM502QOK11A04M4G")
        );
    }

    #[test]
    fn parse_qcfg_usbnet_with_and_without_space() {
        assert_eq!(
            parse_qcfg_usbnet("AT+QCFG=\"usbnet\"\r\n+QCFG: \"usbnet\",1\r\nOK\r\n"),
            Some(1)
        );
        assert_eq!(parse_qcfg_usbnet("+QCFG:\"usbnet\",2\r\nOK\r\n"), Some(2));
        assert_eq!(parse_qcfg_usbnet("OK\r\n"), None);
    }

    #[test]
    fn build_atcmd_args_variants() {
        assert_eq!(
            build_atcmd_args("/dev/smd11", "AT+CSQ", None, None),
            vec!["atcmd", "-p", "/dev/smd11", "--", "AT+CSQ"]
        );
        assert_eq!(
            build_atcmd_args("/dev/smd11", "AT+CMGS=\"10086\"", Some("-100元"), None),
            vec![
                "atcmd",
                "-p",
                "/dev/smd11",
                "--message=-100元",
                "--",
                "AT+CMGS=\"10086\""
            ]
        );
        assert_eq!(
            build_atcmd_args("/dev/smd11", "AT+CMGS=10", None, Some("4F60597D")),
            vec![
                "atcmd",
                "-p",
                "/dev/smd11",
                "--hex-body",
                "4F60597D",
                "--",
                "AT+CMGS=10"
            ]
        );
    }
}
