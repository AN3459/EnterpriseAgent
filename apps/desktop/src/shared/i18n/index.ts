/**
 * Framework-free, fully typed i18n runtime shared by the Electron main process and renderer.
 *
 * - English is the source catalogue and defines `MessageKey` autocompletion.
 * - Locales are plain TypeScript modules (tree-shaken, no filesystem/network loading).
 * - Interpolation uses `{name}` placeholders; plural leaves use CLDR `one`/`other` forms.
 * - Missing keys fall back to English, then to the key itself (never throws in UI code).
 */
import { enUS } from './locales/en-US.js';
import { jaJP } from './locales/ja-JP.js';
import { zhCN } from './locales/zh-CN.js';
import {
  FALLBACK_LOCALE,
  LOCALE_META,
  SUPPORTED_LOCALES,
  isLocale,
  normalizeLocale,
  resolveLocaleFromLanguages,
} from './types.js';
import type { CatalogShape, Locale, MessageLeaf, PluralForms } from './types.js';

export * from './types.js';

export { enUS, jaJP, zhCN };

export type MessageCatalog = CatalogShape<typeof enUS>;
export type MessageKey = MessageKeyPath<MessageCatalog>;
export type TranslateParams = Readonly<Record<string, string | number>>;

/** Recursively builds dotted key paths; plural leaves are terminal keys. */
export type MessageKeyPath<Catalog, Prefix extends string = ''> = {
  [Key in keyof Catalog & string]: Catalog[Key] extends MessageLeaf
    ? `${Prefix}${Key}`
    : `${Prefix}${Key}.${MessageKeyPath<Catalog[Key]>}`;
}[keyof Catalog & string];

export const MESSAGES: Readonly<Record<Locale, MessageCatalog>> = {
  'zh-CN': zhCN,
  'ja-JP': jaJP,
  'en-US': enUS,
};

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function isMessageLeaf(value: unknown): value is MessageLeaf {
  if (typeof value === 'string') return true;
  return isRecord(value) && typeof value.one === 'string' && typeof value.other === 'string';
}

function lookupMessage(catalog: unknown, key: string): MessageLeaf | undefined {
  let current: unknown = catalog;
  for (const segment of key.split('.')) {
    if (!isRecord(current)) return undefined;
    current = current[segment];
  }
  return isMessageLeaf(current) ? current : undefined;
}

const pluralRulesCache = new Map<string, Intl.PluralRules>();
const numberFormatCache = new Map<string, Intl.NumberFormat>();
const dateFormatCache = new Map<string, Intl.DateTimeFormat>();

function effectiveLocale(locale: Locale): Locale {
  return isLocale(locale) ? locale : FALLBACK_LOCALE;
}

function pluralRules(locale: Locale): Intl.PluralRules {
  let rules = pluralRulesCache.get(locale);
  if (!rules) {
    rules = new Intl.PluralRules(LOCALE_META[locale].intlTag);
    pluralRulesCache.set(locale, rules);
  }
  return rules;
}

export function formatNumber(
  locale: Locale,
  value: number,
  options?: Intl.NumberFormatOptions,
): string {
  const active = effectiveLocale(locale);
  const cacheKey = `${active}:${options ? JSON.stringify(options) : ''}`;
  let format = numberFormatCache.get(cacheKey);
  if (!format) {
    format = new Intl.NumberFormat(LOCALE_META[active].intlTag, options);
    numberFormatCache.set(cacheKey, format);
  }
  return format.format(value);
}

export function formatDate(
  locale: Locale,
  value: Date | number,
  options: Intl.DateTimeFormatOptions = { dateStyle: 'medium' },
): string {
  const active = effectiveLocale(locale);
  const cacheKey = `${active}:${JSON.stringify(options)}`;
  let format = dateFormatCache.get(cacheKey);
  if (!format) {
    format = new Intl.DateTimeFormat(LOCALE_META[active].intlTag, options);
    dateFormatCache.set(cacheKey, format);
  }
  return format.format(value);
}

export function formatTime(
  locale: Locale,
  value: Date | number,
  options: Intl.DateTimeFormatOptions = { timeStyle: 'short' },
): string {
  return formatDate(locale, value, options);
}

function selectPluralForm(
  locale: Locale,
  forms: PluralForms,
  count: number | string | undefined,
): string {
  if (typeof count !== 'number' || !Number.isFinite(count)) {
    return forms.other;
  }
  if (pluralRules(locale).select(count) === 'one') return forms.one;
  return forms.other;
}

function interpolate(
  locale: Locale,
  template: string,
  params: TranslateParams | undefined,
): string {
  if (!params) return template;
  return template.replace(/\{(\w+)\}/g, (match, name: string) => {
    const value = params[name];
    if (value === undefined || value === null) return match;
    return typeof value === 'number' ? formatNumber(locale, value) : String(value);
  });
}

/**
 * Translates `key` for `locale` with optional `{placeholder}` interpolation.
 * Falls back to the English catalogue when a key is absent, then to the key itself.
 */
export function translate(locale: Locale, key: MessageKey, params?: TranslateParams): string {
  const active = effectiveLocale(locale);
  const leaf =
    lookupMessage(MESSAGES[active], key) ?? lookupMessage(MESSAGES[FALLBACK_LOCALE], key);
  if (!leaf) return key;
  const template = typeof leaf === 'string' ? leaf : selectPluralForm(active, leaf, params?.count);
  return interpolate(active, template, params);
}

/** Creates a locale-bound translate function, useful for module-level UI helpers. */
export function createTranslator(locale: Locale) {
  return (key: MessageKey, params?: TranslateParams): string => translate(locale, key, params);
}

export type TranslateFn = ReturnType<typeof createTranslator>;

/** Returns the locale metadata used by Intl formatters and the language picker. */
export function getLocaleMeta(locale: Locale) {
  return LOCALE_META[locale];
}

/** Lists every dotted message key, used by runtime catalogue-parity tests. */
export function collectMessageKeys(catalog: unknown, prefix = ''): string[] {
  if (!isRecord(catalog)) return [];
  const keys: string[] = [];
  for (const [key, value] of Object.entries(catalog)) {
    const path = prefix ? `${prefix}.${key}` : key;
    if (isMessageLeaf(value)) keys.push(path);
    else keys.push(...collectMessageKeys(value, path));
  }
  return keys;
}

export {
  FALLBACK_LOCALE,
  LOCALE_META,
  SUPPORTED_LOCALES,
  isLocale,
  normalizeLocale,
  resolveLocaleFromLanguages,
};
