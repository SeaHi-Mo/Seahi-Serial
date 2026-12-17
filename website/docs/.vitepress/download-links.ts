/**
 * 安装包文件名与下载直链的唯一实现（纯函数，不依赖 node:*，页面组件也能用）。
 *
 * 命名以 installer.iss 为准：v0.6.3 起同时发布 x64 / x86 的 Inno 安装包，文件名带
 * 架构后缀；更早的版本只有一个不带架构后缀的 Inno 包。站点旧版本下拉仍要能下载，
 * 所以按版本区分，不能一律拼新名。
 */
export const REPO = 'https://github.com/SeaHi-Mo/Seahi-Serial'
export const MIRROR = 'https://ghfast.top/'

/** 第一次产出带 `-x64` / `-x86` 后缀的 Inno 安装包的版本。 */
const ARCH_AWARE_SINCE = [0, 6, 3] as const

function parseVersion(version: string): number[] | null {
  const v = version.trim().replace(/^v/i, '')
  if (!/^\d+\.\d+\.\d+$/.test(v)) return null
  return v.split('.').map(Number)
}

function isAtLeast(version: number[], floor: readonly number[]): boolean {
  for (let i = 0; i < floor.length; i++) {
    if (version[i] !== floor[i]) return version[i] > floor[i]
  }
  return true
}

/** 某个版本的 Inno 安装包文件名；版本号不合法时返回 null。 */
export function installerFileName(version: string): string | null {
  const parts = parseVersion(version)
  if (!parts) return null
  const v = parts.join('.')
  return isAtLeast(parts, ARCH_AWARE_SINCE)
    ? `Seahi-Serial-Setup-${v}-x64.exe`
    : `Seahi-Serial-Setup-${v}.exe`
}

/** 某个版本的安装包直链（走 ghfast.top 镜像）；版本号不合法时返回 null。 */
export function installerDownloadUrl(version: string): string | null {
  const name = installerFileName(version)
  if (!name) return null
  return `${MIRROR}${REPO}/releases/download/v${version.trim().replace(/^v/i, '')}/${name}`
}
