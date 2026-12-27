import { t } from './index'
import type { MessageKey } from './index'

const EXACT: Record<string, MessageKey> = {
  // Backend gateway / SSH errors (Chinese source).
  密码过长: 'errors.passwordTooLong',
  私钥口令过长: 'errors.passphraseTooLong',
  'SSH 私钥内容过长': 'errors.keyTooLong',
  连接配置不存在: 'errors.connectionNotFound',
  连接配置与目标不匹配: 'backend.targetMismatch',
  会话数已达上限: 'backend.sessionLimit',
  主机或端口格式无效: 'backend.invalidTarget',
  端口范围无效: 'backend.invalidPort',
  'SSH 用户名无效': 'backend.invalidUsername',
  终端尺寸无效: 'backend.invalidTerminalSize',
  保存的密码过长: 'backend.passwordTooLong',
  '存在重复的主机、端口与用户名': 'backend.duplicateTarget',
  凭据存储密钥不可用: 'backend.secretStoreUnavailable',
  加密凭据失败: 'backend.encryptCredential',
  凭据随机数无效: 'backend.invalidNonce',
  凭据密文无效: 'backend.invalidCiphertext',
  凭据解密失败: 'backend.decryptCredential',
  '未提供 SSH 私钥': 'backend.missingPrivateKey',
  'SSH 私钥无效或口令错误': 'backend.invalidPrivateKey',
  // Backend gateway / SSH errors (English source).
  'invalid terminal size': 'backend.invalidTerminalSize',
  'invalid host': 'backend.invalidHost',
  'invalid port': 'backend.invalidPortTarget',
  'invalid username': 'backend.invalidUsernameTarget',
  'expected hello message': 'backend.invalidHello',
  'hello timeout': 'backend.helloTimeout',
  'connection task ended': 'backend.connectionTaskEnded',
  'authentication failed': 'backend.authFailed',
  'prompt channel closed': 'backend.promptClosed',
  'authentication response too long': 'backend.authResponseTooLong',
  'input frame too large': 'backend.inputFrameTooLarge',
  'input rate limit exceeded': 'backend.inputRateLimit',
  'output rate limit exceeded': 'backend.outputRateLimit',
  'ssh channel closed': 'backend.sshChannelClosed',
  'ssh channel ended': 'backend.sshChannelEnded',
  'ws closed': 'backend.wsClosed',
  'ws error': 'backend.wsError',
  'login lease expired': 'backend.loginLeaseExpired',
  'idle timeout': 'backend.idleTimeout',
  'max session lifetime': 'backend.maxLifetime',
  'session cancelled': 'backend.sessionCancelled',
}

/** Translate known backend error/close text; unknown text is returned as-is. */
export function localizeServerText(raw: string): string {
  const text = raw.trim()
  if (!text) return raw
  const exact = EXACT[text]
  if (exact) return t(exact)

  let match = /^最多保存 (\d+) 条连接$/.exec(text)
  if (match) return t('errors.maxConnections', { max: match[1] })

  match = /^主机密钥已变更（(.+?) -> (.+?)），已拒绝连接以防中间人攻击$/.exec(text)
  if (match) return t('backend.hostKeyChanged', { expected: match[1], fingerprint: match[2] })

  match = /^首次连接 (.+?): 主机指纹 (.+?)。输入 yes 信任并继续，其他输入将断开：?$/.exec(text)
  if (match) return t('backend.hostKeyPrompt', { target: match[1], fingerprint: match[2] })

  match = /^(.+)@(.+) 的 SSH 密码：$/.exec(text)
  if (match) return t('backend.passwordPrompt', { username: match[1], target: match[2] })

  match = /^(.+)@(.+) 的 SSH 私钥口令：$/.exec(text)
  if (match) return t('backend.passphrasePrompt', { username: match[1], target: match[2] })

  match = /^ssh protocol error: (.+)$/.exec(text)
  if (match) return t('backend.protocolError', { err: match[1] })

  match = /^host key changed for (.+?): expected (.+?), got (.+)$/.exec(text)
  if (match) return t('backend.hostKeyChanged', { expected: match[2], fingerprint: match[3] })

  match = /^host key rejected for (.+)$/.exec(text)
  if (match) return t('backend.hostKeyRejected', { target: match[1] })

  match = /^known_hosts storage error: (.+)$/.exec(text)
  if (match) return t('backend.knownHostsStorageError', { err: match[1] })

  match = /^ssh session exited \((.+)\)$/.exec(text)
  if (match) return t('backend.sshExited', { code: match[1] })

  match = /^ssh session terminated \((.+)\)$/.exec(text)
  if (match) return t('backend.sshTerminated', { signal: match[1] })

  match = /^序列化凭据失败: (.+)$/.exec(text)
  if (match) return t('backend.serializeCredential', { err: match[1] })

  match = /^生成凭据随机数失败: (.+)$/.exec(text)
  if (match) return t('backend.generateNonce', { err: match[1] })

  match = /^解析凭据失败: (.+)$/.exec(text)
  if (match) return t('backend.parseCredential', { err: match[1] })

  match = /^保存凭据失败: (.+)$/.exec(text)
  if (match) return t('backend.saveCredential', { err: match[1] })

  match = /^保存连接失败: (.+)$/.exec(text)
  if (match) return t('backend.saveConnection', { err: match[1] })

  return raw
}
