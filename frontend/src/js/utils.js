/**
 * 前端通用工具函数：主题同步、剪贴板复制回退、响应式网格计算。
 * 由 App.vue 与 Login.vue 共用，消除重复逻辑。
 */

export const THEME_STORAGE_KEY = 'theme';

/**
 * 同步 DaisyUI `data-theme` 与 Tailwind `.dark` class，保证两套主题机制始终一致。
 * @param {'dark'|'light'} theme
 */
export function applyDocumentTheme(theme) {
  const normalized = theme === 'light' ? 'light' : 'dark';
  document.documentElement.setAttribute('data-theme', normalized);
  document.documentElement.classList.toggle('dark', normalized === 'dark');
  return normalized;
}

/**
 * 读取初始主题偏好（localStorage 优先，其次跟随系统 prefers-color-scheme）。
 * @returns {'dark'|'light'}
 */
export function resolveInitialTheme() {
  const saved = localStorage.getItem(THEME_STORAGE_KEY);
  if (saved === 'dark' || saved === 'light') return saved;
  return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
}

/**
 * 按当前模组支持的 USB 模式数量返回平衡的 Tailwind 网格类名。
 * 所有类名保持完整字面量，供 Tailwind v4 源码扫描器识别。
 * @param {number} count
 * @returns {string}
 */
export function resolveUsbGridClass(count) {
  if (count <= 4) return 'grid-cols-2 lg:grid-cols-4';
  if (count === 5) return 'grid-cols-2 sm:grid-cols-3 lg:grid-cols-5';
  return 'grid-cols-2 sm:grid-cols-3';
}

/**
 * 写入剪贴板，返回是否**真的**写成功。
 * 优先使用异步 Clipboard API；明文 HTTP 下自动回退隐藏 textarea + execCommand('copy')。
 * @param {string} text
 * @returns {Promise<boolean>}
 */
export async function copyText(text) {
  if (navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      // 权限被拒 / 非聚焦文档等，继续走回退路径
    }
  }
  try {
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.setAttribute('readonly', '');
    ta.style.position = 'fixed';
    ta.style.top = '-9999px';
    document.body.appendChild(ta);
    ta.select();
    ta.setSelectionRange(0, text.length);
    const ok = document.execCommand('copy');
    document.body.removeChild(ta);
    return ok;
  } catch {
    return false;
  }
}
