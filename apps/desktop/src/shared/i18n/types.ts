/**
 * Shared i18n primitives used by both the Electron main process and the React renderer.
 *
 * Locale tags follow BCP 47. The catalogue source of truth is `locales/en-US.ts`; every other
 * locale is structurally checked against it at compile time so a missing or misspelled key
 * cannot ship.
 */

export const SUPPORTED_LOCALES = ['zh-CN', 'ja-JP', 'en-US'] as const;

export type Locale = (typeof SUPPORTED_LOCALES)[number];

/** Locale used when the OS language is unsupported or a persisted value is invalid. */
export const FALLBACK_LOCALE: Locale = 'en-US';

/** Plural forms understood by the interpreter (CLDR `one` / `other`). */
export interface PluralForms {
  one: string;
  other: string;
}

export type MessageLeaf = string | PluralForms;

/**
 * Recursively widens the literal English catalogue into the shape every translation must
 * satisfy: same nesting, same keys, but arbitrary translated strings.
 */
export type CatalogShape<Catalog> = {
  [Key in keyof Catalog]: Catalog[Key] extends string
    ? string
    : Catalog[Key] extends PluralForms
      ? PluralForms
      : CatalogShape<Catalog[Key]>;
};

/** Dotted key paths to every message leaf in the catalogue. */
export type MessageKeyPath<Catalog, Prefix extends string = ''> = {
  [Key in keyof Catalog & string]: Catalog[Key] extends MessageLeaf
    ? `${Prefix}${Key}`
    : `${Prefix}${Key}.${MessageKeyPath<Catalog[Key]>}`;
}[keyof Catalog & string];

export interface LocaleMeta {
  readonly code: Locale;
  /** Language name written in the language itself, e.g. `日本語`. */
  readonly nativeName: string;
  /** Name written in English, useful for assistive/technical descriptions. */
  readonly englishName: string;
  /** BCP 47 tag passed to `Intl` formatters. */
  readonly intlTag: string;
}

export const LOCALE_META: Readonly<Record<Locale, LocaleMeta>> = {
  'zh-CN': {
    code: 'zh-CN',
    nativeName: '简体中文',
    englishName: 'Simplified Chinese',
    intlTag: 'zh-CN',
  },
  'ja-JP': {
    code: 'ja-JP',
    nativeName: '日本語',
    englishName: 'Japanese',
    intlTag: 'ja-JP',
  },
  'en-US': {
    code: 'en-US',
    nativeName: 'English',
    englishName: 'English (United States)',
    intlTag: 'en-US',
  },
};

export function isLocale(value: unknown): value is Locale {
  return typeof value === 'string' && (SUPPORTED_LOCALES as readonly string[]).includes(value);
}

/**
 * Normalizes an OS or caller supplied language tag to one of the supported locales.
 * Region-specific tags (`ja-JP`, `zh-Hant-TW`, `en-GB`) collapse to the closest supported variant.
 */
export function normalizeLocale(value: string | null | undefined): Locale | null {
  if (!value) return null;
  if (isLocale(value)) return value;
  const normalized = value.trim().toLowerCase().replace(/_/g, '-');
  if (!normalized) return null;
  const primary = normalized.split('-')[0];
  if (primary === 'zh') return 'zh-CN';
  if (primary === 'ja') return 'ja-JP';
  if (primary === 'en') return 'en-US';
  return null;
}

/** Picks the first supported locale from an ordered OS preference list. */
export function resolveLocaleFromLanguages(
  languages: readonly string[] | null | undefined,
  fallback: Locale = FALLBACK_LOCALE,
): Locale {
  for (const language of languages ?? []) {
    const locale = normalizeLocale(language);
    if (locale) return locale;
  }
  return fallback;
}
