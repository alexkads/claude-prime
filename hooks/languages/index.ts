/** The languages the mod speaks, and how to know which one a person wants. */

import { en } from './en'
import type { Messages } from './en'
import { es } from './es'
import { pt } from './pt'

export type { Messages }

export const LANGUAGES = { en, 'pt-BR': pt, es } satisfies Record<string, Messages>

export type Language = keyof typeof LANGUAGES

/** What a person can choose: `auto` follows Claude Code or the system. */
export const CHOICES = ['auto', ...(Object.keys(LANGUAGES) as Language[])] as const

export type Choice = (typeof CHOICES)[number]

/** A code (`pt_BR.UTF-8`) or the start of a name, in the language itself, in English or in the others. */
const PATTERNS: Record<Language, RegExp> = {
  en: /^(en([^a-z]|$)|engli|ingl)/,
  'pt-BR': /^(pt([^a-z]|$)|portug|brazil|brasil)/,
  es: /^(es([^a-z]|$)|spani|espan|castell|latin american spanish)/,
}

export function languageOf(name: string): Language | undefined {
  const text = name
    .trim()
    .normalize('NFD')
    .replace(/[̀-ͯ]/g, '')
    .toLowerCase()

  return (Object.keys(PATTERNS) as Language[]).find(l => PATTERNS[l].test(text))
}

export type Signs = {
  /** What the person chose in the mod. */
  chosen?: unknown
  /** The `language` setting of Claude Code. */
  claude?: unknown
  /** The answer of `defaults read -g AppleLanguages`, on a Mac. */
  apple?: string
  /** LC_ALL, LC_MESSAGES and LANG. */
  locale?: string
}

/** The first sign that says something wins. A language the mod does not speak gives English. */
export function detect({ chosen, claude, apple = '', locale = '' }: Signs): Language {
  if (typeof chosen === 'string' && Object.hasOwn(LANGUAGES, chosen)) {
    return chosen as Language
  }

  if (typeof claude === 'string' && claude.trim() !== '') {
    return languageOf(claude) ?? 'en'
  }

  // A list, in the order the person prefers.
  const listed = (apple.match(/[A-Za-z]{2,3}(-[A-Za-z0-9]+)*/g) ?? []).map(languageOf)

  return (listed.length > 0 ? listed.find(l => l !== undefined) : languageOf(locale)) ?? 'en'
}
