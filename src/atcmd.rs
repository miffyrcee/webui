//! 内置 AT 命令串口收发助手（通过 `quectel-webui atcmd ...` 子命令调用）。
//!
//! 将原独立的 `atcmd_rs` 二进制并入主程序：
//! - 部署时只需单个可执行文件，彻底消除 PATH / 同目录查找失败问题；
//! - 主进程在 `main()` 入口优先拦截 `atcmd` 子命令，跳过 Tokio 运行时与 TLS 初始化，
//!   在嵌入式 ARMv7 模组上保持极低的子进程启动开销。

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::{self, Read, Write};

use clap::Parser;

/// 子进程调用模式使用的子命令名
pub const ATCMD_SUBCOMMAND: &str = "atcmd";

/// 默认串口路径（Linux 使用 `/dev/smd11`，Windows 使用 `COM3`）
#[cfg(windows)]
pub const DEFAULT_DEVICE_PATH: &str = "COM3";
#[cfg(not(windows))]
pub const DEFAULT_DEVICE_PATH: &str = "/dev/smd11";

/// 判断字符串是否为 Windows COM 端口标识（如 `COM3`、`com12`、`\\.\COM10`）
pub fn is_windows_com_path(path: &str) -> bool {
    let trimmed = path.trim();
    let rest = trimmed
        .strip_prefix(r"\\.\")
        .or_else(|| trimmed.strip_prefix(r"\\?\"))
        .unwrap_or(trimmed);
    let Some(prefix) = rest.get(..3) else {
        return false;
    };
    if !prefix.eq_ignore_ascii_case("COM") {
        return false;
    }
    let digits = &rest[3..];
    !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
}

/// 将 Windows 裸 COM 端口名（如 `COM12`）规范化为 Win32 设备命名空间路径 `\\.\COM12`。
/// COM10 及以上在 Windows CreateFile / OpenOptions 中必须带 `\\.\` 前缀；COM1~COM9 同样兼容。
pub fn normalize_windows_com_path(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.starts_with(r"\\.\") || trimmed.starts_with(r"\\?\") {
        return trimmed.to_string();
    }
    if is_windows_com_path(trimmed) {
        return format!(r"\\.\{}", trimmed.to_ascii_uppercase());
    }
    trimmed.to_string()
}

/// 返回当前平台实际用于 `OpenOptions::open` 的串口路径
pub fn open_serial_path(path: &str) -> String {
    #[cfg(windows)]
    {
        normalize_windows_com_path(path)
    }
    #[cfg(not(windows))]
    {
        path.trim().to_string()
    }
}

/// 检测串口设备是否存在且可访问。
/// Windows 上 `Path::exists("COM3")` 行为不可靠，因此对 COM 口直接尝试打开再立即关闭。
pub fn serial_port_accessible(path: &str) -> bool {
    #[cfg(windows)]
    {
        if is_windows_com_path(path) {
            return OpenOptions::new()
                .read(true)
                .write(true)
                .open(open_serial_path(path))
                .is_ok();
        }
    }
    std::path::Path::new(path).exists()
}

/// 解析 `reg query HKLM\HARDWARE\DEVICEMAP\SERIALCOMM` 输出中的 COM 口列表
pub fn parse_windows_serialcomm_output(output: &str) -> Vec<String> {
    let mut ports = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(port) = trimmed.split_whitespace().last()
            && is_windows_com_path(port)
        {
            let normalized = port.to_ascii_uppercase();
            if !ports.contains(&normalized) {
                ports.push(normalized);
            }
        }
    }
    ports.sort_by_key(|p| {
        p.trim_start_matches(r"\\.\")
            .trim_start_matches(r"\\?\")
            .trim_start_matches("COM")
            .parse::<u32>()
            .unwrap_or(u32::MAX)
    });
    ports
}

/// 枚举当前主机上可用的 USB / 串口设备（零额外依赖）
pub fn detect_serial_ports() -> Vec<String> {
    #[cfg(windows)]
    {
        if let Ok(output) = std::process::Command::new("reg")
            .args(["query", r"HKLM\HARDWARE\DEVICEMAP\SERIALCOMM"])
            .output()
        {
            if output.status.success() {
                let text = String::from_utf8_lossy(&output.stdout);
                return parse_windows_serialcomm_output(&text);
            }
        }
        Vec::new()
    }
    #[cfg(not(windows))]
    {
        let mut ports = Vec::new();
        for candidate in ["/dev/smd11", "/dev/smd7"] {
            if std::path::Path::new(candidate).exists() {
                ports.push(candidate.to_string());
            }
        }
        if let Ok(entries) = std::fs::read_dir("/dev") {
            let mut usb: Vec<String> = entries
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|name| name.starts_with("ttyUSB") || name.starts_with("ttyACM"))
                .map(|name| format!("/dev/{}", name))
                .collect();
            usb.sort();
            ports.extend(usb);
        }
        ports
    }
}

// 终止符列表（纯 ASCII，支持字节切片零分配匹配）
const EXACT_TERMINATORS: &[&[u8]] = &[
    b"BUSY",
    b"ERROR",
    b"NO ANSWER",
    b"NO CARRIER",
    b"NO DIALTONE",
    b"OK",
];

const PREFIX_TERMINATORS: &[&[u8]] = &[b"+CME ERROR:", b"+CMS ERROR:"];

/// 去除字节切片首尾的 ASCII 空白字符 (\r, \n, \t, space)
fn trim_ascii(mut bytes: &[u8]) -> &[u8] {
    while let [first, rest @ ..] = bytes {
        if first.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    while let [rest @ .., last] = bytes {
        if last.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}

/// 检查字节行 trim 后是否匹配已知终止符（零分配）
fn line_is_terminator(line: &[u8]) -> bool {
    let trimmed = trim_ascii(line);
    if trimmed.is_empty() {
        return false;
    }
    EXACT_TERMINATORS.contains(&trimmed)
        || PREFIX_TERMINATORS.iter().any(|&t| trimmed.starts_with(t))
}

#[derive(Parser, Debug)]
#[command(
    name = "quectel-webui atcmd",
    about = "AT command helper for Quectel/MT5700 modems"
)]
struct Cli {
    /// AT command to send to the modem
    at_command: String,

    /// SMS body to write after the modem returns the '>' prompt
    #[arg(short = 'm', long = "message", allow_hyphen_values = true)]
    sms_message: Option<String>,

    /// Hex-encoded raw SMS body (alternative to --message, for UCS2 etc.)
    #[arg(long = "hex-body")]
    hex_body: Option<String>,

    /// Serial / SMD device path (e.g. /dev/smd11, /dev/ttyUSB2, COM3, \\.\COM10)
    #[arg(short = 'p', long = "path", default_value = DEFAULT_DEVICE_PATH)]
    device_path: String,
}

/// 以同步 CLI 模式运行 AT 助手，返回进程退出码（0 表示成功）。
/// `args` 应为 `atcmd` 子命令之后的全部参数。
pub fn run_cli<I, T>(args: I) -> i32
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let iter = std::iter::once(OsString::from("quectel-webui atcmd"))
        .chain(args.into_iter().map(Into::into));

    let cli = match Cli::try_parse_from(iter) {
        Ok(c) => c,
        Err(e) => {
            let _ = e.print();
            return e.exit_code();
        }
    };

    let target_path = open_serial_path(&cli.device_path);

    // Qualcomm SMD 字符设备不支持 O_NONBLOCK 标志。
    // 尝试以非阻塞模式打开会导致 read() 行为不可控，无法通过 WouldBlock 实现非阻塞轮询。
    // 因此 SMD 阻塞读必须用其他方案解决，例如：专用线程 + channel 封装，
    // 或 tokio::spawn_blocking + 取消机制，而不是依赖 O_NONBLOCK。
    // 参见: https://qualcomm.com/smd (Shared Memory Driver)
    let mut file = match OpenOptions::new().read(true).write(true).open(&target_path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("open({}) failed: {}", target_path, e);
            return 1;
        }
    };

    let mut cmd_buf = cli.at_command.as_bytes().to_vec();
    cmd_buf.extend_from_slice(b"\r\n");
    if let Err(e) = file.write_all(&cmd_buf) {
        eprintln!("failed to send '{}' to modem: {}", cli.at_command, e);
        return 1;
    }
    let _ = file.flush();

    if let Err(e) = run_io(
        &mut file,
        cli.sms_message.as_deref(),
        cli.hex_body.as_deref(),
    ) {
        eprintln!("I/O error: {}", e);
        return 1;
    }

    0
}

/// 写入短信正文并追加 Ctrl+Z (0x1A) 结束符
fn write_sms_payload(device: &mut impl Write, payload: &[u8]) -> io::Result<()> {
    device.write_all(payload)?;
    device.write_all(&[0x1A])?;
    device.flush()
}

/// 核心 I/O 读写循环
fn run_io(
    device: &mut (impl Read + Write),
    sms_message: Option<&str>,
    hex_body: Option<&str>,
) -> io::Result<()> {
    // 增大读取缓冲区到 4096 字节，提高接收大量短信时的读取效率
    let mut read_buf = [0_u8; 4096];
    let mut line = Vec::with_capacity(512);
    let mut sms_written = false;

    loop {
        let n = device.read(&mut read_buf)?;
        if n == 0 {
            eprintln!("EOF from modem");
            return Ok(());
        }

        let chunk = &read_buf[..n];
        io::stdout().write_all(chunk)?;
        io::stdout().flush()?;

        for &b in chunk {
            // 【核心修复】：将 '\r' 和 '\n' 都作为行分隔符！
            // 只要遇到 '\r' 或 '\n'，立即检查 line 缓冲区中的文本是否是 OK / ERROR
            if b == b'\n' || b == b'\r' {
                if !line.is_empty() {
                    if line_is_terminator(&line) {
                        return Ok(());
                    }
                    line.clear();
                }
            } else {
                line.push(b);

                // 检测短信 Prompt `>`（只有 line 很短时才可能匹配）
                if !sms_written && line.len() <= 2 && trim_ascii(&line) == b">" {
                    if let Some(message) = sms_message {
                        write_sms_payload(device, message.as_bytes())?;
                        sms_written = true;
                    } else if let Some(hex) = hex_body {
                        let bytes = hex::decode(hex)
                            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                        write_sms_payload(device, &bytes)?;
                        sms_written = true;
                    }
                }

                // 防止异常长数据导致 line 无限膨胀
                if line.len() >= 8192 {
                    line.clear();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ─── Terminator 匹配测试 ───

    #[test]
    fn test_terminator_ok() {
        assert!(line_is_terminator(b"OK\r\n"));
        assert!(line_is_terminator(b"OK\n"));
        assert!(line_is_terminator(b"OK\r"));
        assert!(line_is_terminator(b"OK"));
    }

    #[test]
    fn test_terminator_error() {
        assert!(line_is_terminator(b"ERROR\r\n"));
        assert!(line_is_terminator(b"ERROR\n"));
    }

    #[test]
    fn test_terminator_cme_error() {
        assert!(line_is_terminator(b"+CME ERROR: 50\r\n"));
        assert!(line_is_terminator(b"+CME ERROR: 50\n"));
    }

    #[test]
    fn test_terminator_cms_error() {
        assert!(line_is_terminator(b"+CMS ERROR: 500\r\n"));
    }

    #[test]
    fn test_terminator_busy() {
        assert!(line_is_terminator(b"BUSY\r\n"));
    }

    #[test]
    fn test_terminator_no_answer() {
        assert!(line_is_terminator(b"NO ANSWER\r\n"));
    }

    #[test]
    fn test_terminator_no_carrier() {
        assert!(line_is_terminator(b"NO CARRIER\r\n"));
    }

    #[test]
    fn test_terminator_no_dialtone() {
        assert!(line_is_terminator(b"NO DIALTONE\r\n"));
    }

    #[test]
    fn test_terminator_data_lines_not_triggered() {
        assert!(!line_is_terminator(b"+CPIN: READY\r\n"));
        assert!(!line_is_terminator(b"+CMGL: 0,\"REC READ\",\"10086\"\r\n"));
        assert!(!line_is_terminator(b"AT+CGMR\r\n"));
    }

    #[test]
    fn test_terminator_partial_match_safe() {
        assert!(!line_is_terminator(b"OK_SOMETHING\r\n"));
        assert!(!line_is_terminator(b"ERROR_SOMETHING\r\n"));
    }

    #[test]
    fn test_terminator_empty_or_garbage() {
        assert!(!line_is_terminator(b""));
        assert!(!line_is_terminator(b"\r\n"));
        assert!(!line_is_terminator(b" \r\n"));
    }

    // ─── CLI 参数解析测试 ───

    #[test]
    fn test_cli_parse_with_separator() {
        let cli = Cli::try_parse_from([
            "quectel-webui atcmd",
            "-p",
            "/dev/smd11",
            "--hex-body",
            "4F60597D",
            "--",
            "AT+CMGS=10",
        ])
        .unwrap();
        assert_eq!(cli.device_path, "/dev/smd11");
        assert_eq!(cli.hex_body.as_deref(), Some("4F60597D"));
        assert_eq!(cli.at_command, "AT+CMGS=10");
        assert!(cli.sms_message.is_none());
    }

    // ─── 模拟缺失 \n 时的正常终止 ───

    struct SimulatedModem {
        read_data: io::Cursor<Vec<u8>>,
        written: Vec<u8>,
    }

    impl SimulatedModem {
        fn new(output: &[u8]) -> Self {
            Self {
                read_data: io::Cursor::new(output.to_vec()),
                written: Vec::new(),
            }
        }
    }

    impl Read for SimulatedModem {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.read_data.read(buf)
        }
    }

    impl Write for SimulatedModem {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.written.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn test_read_loop_without_lf_before_ok() {
        // 模拟短信正文只有 \r 没有 \n 紧接着 OK\r\n 的情况，依然能正常识别退出
        let mut modem = SimulatedModem::new(b"+CMGL: 0,\"REC READ\"\rSMS_TEXT_WITHOUT_LF\rOK\r\n");
        run_io(&mut modem, None, None).unwrap();
    }

    #[test]
    fn test_sms_prompt_trigger() {
        // 模拟 SMS prompt `>` 后写入消息 + Ctrl+Z，然后 OK 退出
        let mut modem = SimulatedModem::new(b"\r\n> \r\nOK\r\n");
        run_io(&mut modem, Some("Hello Modem"), None).unwrap();
        assert_eq!(modem.written, b"Hello Modem\x1A");
    }

    #[test]
    fn test_hex_body_trigger() {
        // 模拟 SMS prompt `>` 后写入 hex 解码原始字节 + Ctrl+Z
        // "你好" 的 UCS2 十六进制编码（UTF-16 BE）
        let mut modem = SimulatedModem::new(b"\r\n> \r\nOK\r\n");
        run_io(&mut modem, None, Some("4F60597D")).unwrap();
        assert_eq!(modem.written, b"\x4F\x60\x59\x7D\x1A");
    }

    // ─── Windows COM 端口兼容测试 ───

    #[test]
    fn test_windows_com_path_helpers() {
        assert!(is_windows_com_path("COM3"));
        assert!(is_windows_com_path("com12"));
        assert!(is_windows_com_path(r"\\.\COM10"));
        assert!(!is_windows_com_path("/dev/smd11"));
        assert!(!is_windows_com_path("COM"));
        assert!(!is_windows_com_path("COMABC"));
        // 非 ASCII 路径不可因字节切片边界触发 Panic
        assert!(!is_windows_com_path("a中"));
        assert!(!is_windows_com_path("中文COM3"));

        assert_eq!(normalize_windows_com_path("com3"), r"\\.\COM3");
        assert_eq!(normalize_windows_com_path("COM12"), r"\\.\COM12");
        assert_eq!(normalize_windows_com_path(r"\\.\COM10"), r"\\.\COM10");
        assert_eq!(normalize_windows_com_path("/dev/ttyUSB2"), "/dev/ttyUSB2");
    }

    #[test]
    fn test_cli_parse_hyphen_sms_message() {
        let cli = Cli::try_parse_from([
            "quectel-webui atcmd",
            "-p",
            "/dev/smd11",
            "--message=-100元",
            "--",
            "AT+CMGS=\"10086\"",
        ])
        .unwrap();
        assert_eq!(cli.sms_message.as_deref(), Some("-100元"));
        assert_eq!(cli.at_command, "AT+CMGS=\"10086\"");
    }

    #[test]
    fn test_parse_windows_serialcomm_output() {
        let sample = "\r\nHKEY_LOCAL_MACHINE\\HARDWARE\\DEVICEMAP\\SERIALCOMM\r\n\
                      \\Device\\USBSER000    REG_SZ    COM12\r\n\
                      \\Device\\QCUSB_COM3_1    REG_SZ    COM3\r\n\
                      \\Device\\QCUSB_COM5_2    REG_SZ    COM5\r\n";
        assert_eq!(
            parse_windows_serialcomm_output(sample),
            vec!["COM3", "COM5", "COM12"]
        );
    }
}
