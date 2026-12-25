/**
 * 前端共享静态常量：模式名称、导航元信息、硬件规格标签、APN 预设与快捷 AT 指令。
 * 从 App.vue 抽离，便于集中维护与单元测试校验。
 */

export const MODE_NAMES = {
  0: 'RMNET (QMI)',
  1: 'ECM (Linux/Mac 免驱)',
  2: 'MBIM (Win10/11 原生)',
  3: 'RNDIS (Windows 免驱)',
  4: 'NCM (SDX55)',
  5: 'NCM (SDX62 高速网卡)',
};

export const TAB_META = {
  dashboard: { title: '仪表盘', sub: '实时遥测与射频概览' },
  network: { title: '蜂窝与射频', sub: '接入配置、锁频锁区与诊断' },
  sms: { title: '短信中心', sub: '收件箱与短信发送' },
  usb: { title: 'USB 配置', sub: '枚举协议与网卡模式' },
  logs: { title: '系统日志', sub: '后端实时环形日志' },
};

export const SPEC_LABELS = {
  manufacturer: '制造商',
  model: '模组型号',
  firmwareVersion: '固件版本',
  imei: 'IMEI',
  serial: '序列号',
  simStatus: 'SIM 状态',
  hwVersion: '硬件版本',
  moduleType: '模块类型',
  imsi: 'IMSI',
  iccid: 'ICCID',
  phone: '本机号码',
  netStatus: '注册状态',
  signal: '信号强度',
  temperature: '温度',
  bands: '支持频段',
  maxRate: '理论速率',
  volte: 'VoLTE',
  gnss: 'GNSS 定位',
};

export const APN_PRESETS = [
  { value: 'custom', label: '自定义输入 (Custom)...' },
  { value: '3gnet', label: '中国联通 - 3gnet' },
  { value: 'wonet', label: '中国联通 - wonet (5G)' },
  { value: 'ctnet', label: '中国电信 - ctnet' },
  { value: 'ctlte', label: '中国电信 - ctlte' },
  { value: 'cmnet', label: '中国移动 - cmnet' },
  { value: 'cmiot', label: '中国移动 - cmiot' },
  { value: 'cbnet', label: '中国广电 - cbnet' },
  { value: 'ims', label: 'IMS 专网 - ims' },
];

export const QUICK_AT_COMMANDS = [
  { label: '信号 CSQ', cmd: 'AT+CSQ' },
  { label: '运营商 COPS?', cmd: 'AT+COPS?' },
  { label: 'IP CGPADDR', cmd: 'AT+CGPADDR' },
  { label: '服务小区 QENG', cmd: 'AT+QENG="servingcell"' },
  { label: '重启 CFUN=1,1', cmd: 'AT+CFUN=1,1' },
];
