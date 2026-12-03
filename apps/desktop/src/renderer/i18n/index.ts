/**
 * Renderer i18n facade.
 *
 * Holds the active UI locale in a small observable store so:
 * - non-React helpers can translate without prop-drilling (`getActiveLocale` / `t`),
 * - React components re-render on language change via `useI18n()`.
 *
 * The persisted value lives in the Electron main process (`HostSettings.locale`) and is applied
 * by `AppRuntime` during boot and whenever the language picker changes it.
 */
import { useMemo } from 'react';
import {
  FALLBACK_LOCALE,
  LOCALE_META,
  createTranslator,
  formatDate as formatDateFor,
  formatNumber as formatNumberFor,
  formatTime as formatTimeFor,
  isLocale,
  resolveLocaleFromLanguages,
  translate,
} from '../../shared/i18n/index.js';
import type {
  Locale,
  LocaleMeta,
  MessageKey,
  TranslateFn,
  TranslateParams,
} from '../../shared/i18n/index.js';
import { createNamedStore, useStore } from '../reactive-store/index.js';

function detectInitialLocale(): Locale {
  if (typeof navigator === 'undefined') return FALLBACK_LOCALE;
  const languages =
    Array.isArray(navigator.languages) && navigator.languages.length > 0
      ? navigator.languages
      : navigator.language
        ? [navigator.language]
        : [];
  return resolveLocaleFromLanguages(languages);
}

const localeStore = createNamedStore<Locale>(detectInitialLocale(), 'i18n-locale');

export function getActiveLocale(): Locale {
  return localeStore.get();
}

/** Applies the locale to the document (`lang`, data attribute, and localized window title). */
export function applyLocaleToDocument(locale: Locale): void {
  if (typeof document === 'undefined') return;
  const meta = LOCALE_META[locale];
  document.documentElement.lang = meta.intlTag;
  document.documentElement.dataset.locale = locale;
  document.documentElement.dir = 'ltr';
  document.title = translate(locale, 'app.windowTitle');
}

/** Switches the active renderer locale immediately and synchronizes the document. */
export function setActiveLocale(locale: Locale): void {
  if (!isLocale(locale)) return;
  localeStore.set(locale);
  applyLocaleToDocument(locale);
}

export { FALLBACK_LOCALE, LOCALE_META, SUPPORTED_LOCALES } from '../../shared/i18n/index.js';

export type { Locale, LocaleMeta, MessageKey, TranslateFn, TranslateParams };

export interface I18nApi {
  readonly locale: Locale;
  readonly meta: LocaleMeta;
  readonly t: TranslateFn;
  readonly formatDate: (value: Date | number, options?: Intl.DateTimeFormatOptions) => string;
  readonly formatTime: (value: Date | number, options?: Intl.DateTimeFormatOptions) => string;
  readonly formatNumber: (value: number, options?: Intl.NumberFormatOptions) => string;
}

function createI18nApi(locale: Locale): I18nApi {
  return {
    locale,
    meta: LOCALE_META[locale],
    t: createTranslator(locale),
    formatDate: (value, options) => formatDateFor(locale, value, options),
    formatTime: (value, options) => formatTimeFor(locale, value, options),
    formatNumber: (value, options) => formatNumberFor(locale, value, options),
  };
}

/** Subscribes the calling component to locale changes and returns bound translators/formatters. */
export function useI18n(): I18nApi {
  const locale = useStore(localeStore);
  return useMemo(() => createI18nApi(locale), [locale]);
}

/** Non-React translator bound to the currently active locale. */
export function t(key: MessageKey, params?: TranslateParams): string {
  return translate(getActiveLocale(), key, params);
}
